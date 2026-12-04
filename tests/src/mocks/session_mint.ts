import { DEFAULT_USER_AGENT } from '$lib/utils';
import { createHash, createHmac, randomBytes, randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { createClient } from 'redis';

type ServerTestConfig = {
    service: {
        sessionSecret: string;
        sessionTtl: number;
        sessionRedisCns: string;
    };
};

type CreateUserSessionInput = {
    userId?: string;
    name?: string;
    isEmailConfirmed?: boolean;
    isLinked?: boolean;
    roles?: string[];
    userAgent?: string;
};

type UpdateUserInput = {
    name?: string;
    isEmailConfirmed?: boolean;
    isLinked?: boolean;
    roles?: string[];
    userAgent?: string;
};

export type MintedSession = {
    sessionCookie: string;
    userId: string;
    sessionKeyHex: string;
    fingerprint: string;
};

export class SessionMint {
    private readonly signingKey: Buffer;
    private readonly createdSessions = new Set<string>();

    private constructor(
        private readonly redisUrl: string,
        private readonly sessionTtlSeconds: number,
        sessionSecretBase64UrlNoPad: string
    ) {
        const masterKey = decodeBase64UrlNoPad(sessionSecretBase64UrlNoPad);
        if (masterKey.length < 32) {
            throw new Error(`sessionSecret is too short: expected >= 32 bytes, got ${masterKey.length}`);
        }

        // Rust cookie::Key::signing() uses the first 32 bytes for HMAC-SHA256 signing.
        this.signingKey = masterKey.subarray(0, 32);
    }

    public static async fromServerConfig(
        configPath = path.join(__dirname, '../../../services/config/common.mock.json')
    ): Promise<SessionMint> {
        const content = await readFile(configPath, 'utf-8');
        const config = JSON.parse(content) as ServerTestConfig;
        const service = config.service;
        return new SessionMint(
            unrestrictedRedisUrl(service.sessionRedisCns),
            service.sessionTtl,
            service.sessionSecret
        );
    }

    public async createUserSession(input: CreateUserSessionInput = {}): Promise<MintedSession> {
        const userId = input.userId ?? randomUUID();
        const sessionKeyHex = randomBytes(16).toString('hex');
        const fingerprint = fingerprintFromUserAgent(input.userAgent ?? DEFAULT_USER_AGENT);

        const userData = {
            name: input.name ?? `Minted_${userId.slice(0, 8)}`,
            isEmailConfirmed: input.isEmailConfirmed ?? false,
            isLinked: input.isLinked ?? false,
            roles: input.roles ?? []
        };

        const keys = sessionRedisKeys(userId, sessionKeyHex);
        const info = {
            fingerprint,
            agent: input.userAgent ?? DEFAULT_USER_AGENT,
            country: null,
            region: null,
            city: null
        };

        await this.withRedis(async (redis) => {
            await redis.hSet(keys.userKey, {
                [keys.infoField]: JSON.stringify(info),
                [keys.userField]: JSON.stringify(userData),
                [keys.expiresAtField]: String(Date.now() + this.sessionTtlSeconds * 1000),
                [keys.maxExpiresAtField]: String(Date.now() + 24 * 3600 * 1000),
                [keys.createdAtField]: String(Date.now())
            });
            await redis.expire(keys.userKey, this.sessionTtlSeconds);
        });
        this.createdSessions.add(this.sessionIdentity(userId, sessionKeyHex));

        const sidPayload = {
            u: userId,
            key: sessionKeyHex,
            fp: fingerprint
        };

        return {
            sessionCookie: this.signSidPayload(sidPayload),
            userId,
            sessionKeyHex,
            fingerprint
        };
    }

    public async updateUser(session: MintedSession, input: UpdateUserInput = {}): Promise<MintedSession> {
        const keys = sessionRedisKeys(session.userId, session.sessionKeyHex);

        await this.withRedis(async (redis) => {
            const rawData = await redis.hGet(keys.userKey, keys.userField);
            if (!rawData) {
                throw new Error('Cannot update session user: session data not found in Redis');
            }

            const data = JSON.parse(rawData) as {
                name: string;
                isEmailConfirmed: boolean;
                isLinked: boolean;
                roles: string[];
            };

            const nextData = {
                name: input.name ?? data.name,
                isEmailConfirmed: input.isEmailConfirmed ?? data.isEmailConfirmed,
                isLinked: input.isLinked ?? data.isLinked,
                roles: input.roles ?? data.roles
            };

            await redis.hSet(keys.userKey, keys.userField, JSON.stringify(nextData));

            if (input.userAgent !== undefined) {
                const rawInfo = await redis.hGet(keys.userKey, keys.infoField);
                if (!rawInfo) {
                    throw new Error('Cannot update session user: session info not found in Redis');
                }
                const info = JSON.parse(rawInfo) as { fingerprint: string; agent: string };
                info.fingerprint = fingerprintFromUserAgent(input.userAgent);
                info.agent = input.userAgent;
                await redis.hSet(keys.userKey, keys.infoField, JSON.stringify(info));
            }
        });

        const nextFingerprint =
            input.userAgent !== undefined ? fingerprintFromUserAgent(input.userAgent) : session.fingerprint;

        const sidPayload = {
            u: session.userId,
            key: session.sessionKeyHex,
            fp: nextFingerprint
        };

        return {
            ...session,
            fingerprint: nextFingerprint,
            sessionCookie: this.signSidPayload(sidPayload)
        };
    }

    public async deleteUser(session: MintedSession): Promise<void> {
        const keys = sessionRedisKeys(session.userId, session.sessionKeyHex);
        await this.withRedis(async (redis) => {
            await redis.hDel(keys.userKey, [
                keys.infoField,
                keys.userField,
                keys.expiresAtField,
                keys.maxExpiresAtField,
                keys.createdAtField
            ]);
        });
        this.createdSessions.delete(this.sessionIdentity(session.userId, session.sessionKeyHex));
    }

    public async teardownCreatedSessions(): Promise<void> {
        if (this.createdSessions.size === 0) {
            return;
        }
        const sessions = Array.from(this.createdSessions.values());
        await this.withRedis(async (redis) => {
            for (const session of sessions) {
                const [userId, sessionKeyHex] = session.split(':');
                const keys = sessionRedisKeys(userId, sessionKeyHex);
                await redis.hDel(keys.userKey, [
                    keys.infoField,
                    keys.userField,
                    keys.expiresAtField,
                    keys.maxExpiresAtField,
                    keys.createdAtField
                ]);
            }
        });
        this.createdSessions.clear();
    }

    private signSidPayload(payload: object): string {
        const rawJson = JSON.stringify(payload);
        const digest = createHmac('sha256', this.signingKey).update(rawJson).digest('base64');
        return encodeURIComponent(`${digest}${rawJson}`);
    }

    private async withRedis<T>(fn: (redis: ReturnType<typeof createClient>) => Promise<T>): Promise<T> {
        const redis = createClient({ url: this.redisUrl });
        await redis.connect();
        try {
            return await fn(redis);
        } finally {
            await redis.disconnect();
        }
    }

    private sessionIdentity(userId: string, sessionKeyHex: string): string {
        return `${userId}:${sessionKeyHex}`;
    }
}

// The configured session store connection is the read-only `shine` ACL user. The mint writes sessions directly,
// so it connects without credentials, as the unrestricted default user of the test Redis.
function unrestrictedRedisUrl(cns: string): string {
    const url = new URL(cns);
    url.username = '';
    url.password = '';
    return url.toString();
}

function decodeBase64UrlNoPad(value: string): Buffer {
    const normalized = value.replace(/-/g, '+').replace(/_/g, '/');
    const padding = normalized.length % 4 === 0 ? '' : '='.repeat(4 - (normalized.length % 4));
    return Buffer.from(`${normalized}${padding}`, 'base64');
}

function fingerprintFromUserAgent(userAgent: string): string {
    if (!userAgent) {
        return 'unknown';
    }
    const hash = createHash('sha256').update(userAgent).digest();
    return hash.toString('base64url');
}

// One hash per user, `session:{<shard>}:<user>`, with five fields per session. The shard is the first
// byte of the user id modulo 64 and must match the identity writer and the shared reader.
function sessionRedisKeys(
    userId: string,
    sessionKeyHex: string
): {
    userKey: string;
    infoField: string;
    userField: string;
    expiresAtField: string;
    maxExpiresAtField: string;
    createdAtField: string;
} {
    const userIdNoDash = userId.replace(/-/g, '');
    const shard = (parseInt(userIdNoDash.slice(0, 2), 16) % 64).toString(16).padStart(2, '0');
    const keyHash = createHash('sha256').update(Buffer.from(sessionKeyHex, 'hex')).digest('hex');
    return {
        userKey: `session:{${shard}}:${userIdNoDash}`,
        infoField: `${keyHash}:info`,
        userField: `${keyHash}:user`,
        expiresAtField: `${keyHash}:expires_at`,
        maxExpiresAtField: `${keyHash}:max_expires_at`,
        createdAtField: `${keyHash}:created_at`
    };
}
