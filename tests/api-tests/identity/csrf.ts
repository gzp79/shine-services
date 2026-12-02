import { expect, test } from '$fixtures/setup';

type CsrfToken = { token: string; ttl: number };

test.describe('CSRF token', () => {
    test('Token request without a session shall be rejected', async ({ api }) => {
        const response = await api.auth.getCsrfTokenRequest(null, 'delete-user');
        expect(response).toHaveStatus(401);
    });

    test('Token request with an unknown purpose shall be rejected', async ({ api }) => {
        const user = await api.testUsers.createGuest();

        for (const purpose of ['', 'unknown', 'Delete-User']) {
            const response = await api.auth.getCsrfTokenRequest(user.sid, purpose);
            expect(response, `purpose: ${purpose}`).toHaveStatus(400);
        }
    });

    test('Token request shall return a non-cacheable token with a time to live', async ({ api }) => {
        const user = await api.testUsers.createGuest();

        const response = await api.auth.getCsrfTokenRequest(user.sid, 'delete-user');
        expect(response).toHaveStatus(200);
        expect(response).toHaveHeader('cache-control', 'no-store');

        const { token, ttl } = (await response.json()) as CsrfToken;
        expect(token).toMatch(/^[A-Za-z0-9_-]{20,}$/);

        // the ttl is a config value (ttlCsrfToken), the expiry of the token is checked by the Rust tests
        expect(ttl).toBeGreaterThan(0);
        expect(ttl).toBeLessThanOrEqual(24 * 60 * 60);
    });

    // The client reads the token with a credentialed cross-origin fetch, so the CORS layer must let the allowed
    // origins read the response and must keep every other origin from reading it.
    test.describe('Cross-origin token request', () => {
        test('Token shall be readable from the allowed origins', async ({ api }) => {
            const user = await api.testUsers.createGuest();
            const url = new URL(api.auth.serviceUrl);
            const origins = [
                `${url.protocol}//${url.hostname}:${url.port}`,
                `${url.protocol}//subdom.${url.hostname}:${url.port}`,
                `${url.protocol}//${url.hostname}:123`
            ];

            for (const origin of origins) {
                const response = await api.auth
                    .getCsrfTokenRequest(user.sid, 'delete-user')
                    .withHeaders({ Origin: origin });
                expect(response, origin).toHaveStatus(200);
                expect(response, origin).toHaveHeader('access-control-allow-origin', origin);
                expect(response, origin).toHaveHeader('access-control-allow-credentials', 'true');
                const { token } = (await response.json()) as CsrfToken;
                expect(token, origin).toBeTruthy();
            }
        });

        test('Token shall not be readable from other origins', async ({ api }) => {
            const user = await api.testUsers.createGuest();

            for (const origin of ['https://example.com', 'file://localhost', 'null']) {
                const response = await api.auth
                    .getCsrfTokenRequest(user.sid, 'delete-user')
                    .withHeaders({ Origin: origin });
                expect(response, origin).toHaveHeader('access-control-allow-origin', undefined);
            }
        });
    });
});
