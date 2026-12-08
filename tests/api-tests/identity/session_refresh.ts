import { expect, test } from '$fixtures/setup';
import { MintedSession, SessionMint } from '$lib/mocks/session_mint';
import { parseSignedCookie } from '$lib/utils';

test.describe('Session refresh', () => {
    let mint: SessionMint;

    test.beforeAll(async () => {
        mint = await SessionMint.fromServerConfig();
    });

    test.afterEach(async () => {
        await mint.teardownCreatedSessions();
    });

    test('Refresh without a session shall fail', async ({ api }) => {
        const response = await api.session.refreshSessionRequest(null);
        expect(response).toHaveStatus(401);
    });

    test('Refresh of a logged out session shall fail', async ({ api }) => {
        const user = await api.testUsers.createGuest({});
        await api.auth.logout(user.sid, null, false);

        const response = await api.session.refreshSessionRequest(user.sid);
        expect(response).toHaveStatus(401);
    });

    test('Refresh shall start the session lifetime again and keep the cookie valid', async ({ api }) => {
        const user = await api.testUsers.createGuest({});

        // the time left is in whole seconds, so a pause is what makes the refresh visible
        await new Promise((resolve) => setTimeout(resolve, 2100));
        const before = await api.user.getUserInfo(user.sid, 'fast');

        const refreshed = await api.session.refreshSession(user.sid);
        expect(refreshed.userId).toEqual(before.userId);
        expect(refreshed.name).toEqual(before.name);
        expect(refreshed.roles).toEqual(before.roles);
        expect(refreshed.details).toBeNull();
        expect(refreshed.remainingSessionTime).toBeGreaterThan(before.remainingSessionTime);
        expect(refreshed.sessionLength).toBeGreaterThanOrEqual(before.sessionLength);

        // the same cookie is still the session, with the longer life
        const after = await api.user.getUserInfo(user.sid, 'fast');
        expect(after.remainingSessionTime).toBeGreaterThan(before.remainingSessionTime);
    });

    test('Refresh shall bring a stale session snapshot in line with the database', async ({ api }) => {
        const user = await api.testUsers.createGuest({});
        const real = await api.user.getUserInfo(user.sid, 'fast');
        expect(real.roles).toEqual([]);

        // damage the snapshot of the real session in Redis, as a missed role event would
        const payload = parseSignedCookie(user.sid);
        const session: MintedSession = {
            sessionCookie: user.sid,
            userId: payload.u,
            sessionKeyHex: payload.key,
            fingerprint: payload.fp
        };
        await mint.updateUser(session, { name: 'stale', roles: ['Stale'] });
        const stale = await api.user.getUserInfo(user.sid, 'fast');
        expect(stale.name).toEqual('stale');
        expect(stale.roles).toEqual(['Stale']);

        const refreshed = await api.session.refreshSession(user.sid);
        expect(refreshed.name).toEqual(real.name);
        expect(refreshed.roles).toEqual([]);

        const after = await api.user.getUserInfo(user.sid, 'fast');
        expect(after.name).toEqual(real.name);
        expect(after.roles).toEqual([]);
    });

    test('Refresh of a session of a deleted identity shall fail and remove the session', async ({ api }) => {
        // a minted session has no identity in the database, as if the user was deleted and the cleanup failed
        const minted = await mint.createUserSession();
        const before = await api.user.getUserInfoRequest(minted.sessionCookie, 'fast');
        expect(before).toHaveStatus(200);

        const response = await api.session.refreshSessionRequest(minted.sessionCookie);
        expect(response).toHaveStatus(401);

        const after = await api.user.getUserInfoRequest(minted.sessionCookie, 'fast');
        expect(after).toHaveStatus(401);
    });
});
