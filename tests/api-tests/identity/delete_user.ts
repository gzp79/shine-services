import { expect, test } from '$fixtures/setup';
import { getPageProblem, getPageRedirectUrl } from '$lib/api/utils';
import { createUrl } from '$lib/utils';

test.describe('Delete user', () => {
    test.describe('validation errors', () => {
        test('Delete without a session shall fail with login required', async ({ api }) => {
            const response = await api.auth.deleteUserRequest(null, null, 'any-token');
            expect(response).toHaveStatus(200);

            const text = await response.text();
            expect(getPageRedirectUrl(text)).toEqual(
                createUrl(api.auth.defaultRedirects.errorUrl, { errorType: 'auth-login-required' })
            );
            expect(getPageProblem(text)).toEqual(
                expect.objectContaining({
                    type: 'auth-login-required',
                    status: 401,
                    extension: null,
                    sensitive: null
                })
            );

            const cookies = response.cookies();
            expect(cookies.sid).toBeClearCookie();
        });

        test('Delete with missing confirmation shall fail with not-confirmed', async ({ api, adminUser }) => {
            const user = await api.testUsers.createGuest();

            const response = await api.auth.deleteUser(user.sid, null);
            expect(response).toHaveStatus(200);

            const text = await response.text();
            expect(getPageRedirectUrl(text)).toEqual(
                createUrl(api.auth.defaultRedirects.errorUrl, { errorType: 'auth-not-confirmed' })
            );
            expect(getPageProblem(text)).toEqual(
                expect.objectContaining({
                    type: 'auth-not-confirmed',
                    status: 409,
                    extension: null,
                    sensitive: null
                })
            );

            // Failed deletion shall not remove the user
            const searchResult = await api.user.searchIdentities(adminUser.sid, { userId: user.userId });
            expect(searchResult.identities).toHaveLength(1);
        });

        // The token is the defense against a forged form post of a logged-in user. The checks of the token itself
        // (purpose, session and user binding) are in the Rust tests of the CSRF service.
        for (const [title, token] of [
            ['missing', null],
            ['invalid', 'not-a-valid-token'],
            ['empty', '']
        ] as const) {
            test(`Delete with ${title} csrf token shall fail and keep the user`, async ({ api, adminUser }) => {
                const user = await api.testUsers.createGuest();

                const response = await api.auth.deleteUserRequest(user.sid, user.name, token);
                expect(response).toHaveStatus(200);

                const problem = getPageProblem(await response.text());
                expect(problem).toEqual(
                    expect.objectContaining(
                        token === null
                            ? { type: 'auth-input-error', status: 400 }
                            : { type: 'auth-invalid-csrf', status: 403 }
                    )
                );

                const searchResult = await api.user.searchIdentities(adminUser.sid, { userId: user.userId });
                expect(searchResult.identities).toHaveLength(1);
            });
        }

        test('Delete with the csrf token of another user shall fail and keep the user', async ({ api, adminUser }) => {
            const user = await api.testUsers.createGuest();
            const other = await api.testUsers.createGuest();
            const otherToken = await api.auth.getCsrfToken(other.sid, 'delete-user');

            const response = await api.auth.deleteUserRequest(user.sid, user.name, otherToken);
            expect(response).toHaveStatus(200);
            expect(getPageProblem(await response.text())).toEqual(
                expect.objectContaining({ type: 'auth-invalid-csrf', status: 403 })
            );

            const searchResult = await api.user.searchIdentities(adminUser.sid, { userId: user.userId });
            expect(searchResult.identities).toHaveLength(1);
        });

        // A browser sends the Origin of the page on a cross-origin form post. The token is the main defence, the
        // origin check stops a post from a page that is not an allowed origin even if it got a token. The matcher is
        // covered by the Rust tests of the helper, here is the wiring to the config.
        for (const origin of ['https://example.com', 'null', 'file://localhost']) {
            test(`Delete from the not allowed origin ${origin} shall fail and keep the user`, async ({
                api,
                adminUser
            }) => {
                const user = await api.testUsers.createGuest();
                const token = await api.auth.getCsrfToken(user.sid, 'delete-user');

                const response = await api.auth
                    .deleteUserRequest(user.sid, user.name, token)
                    .withHeaders({ Origin: origin });
                expect(response).toHaveStatus(200);
                expect(getPageProblem(await response.text())).toEqual(
                    expect.objectContaining({ type: 'auth-invalid-csrf', status: 403 })
                );

                const searchResult = await api.user.searchIdentities(adminUser.sid, { userId: user.userId });
                expect(searchResult.identities).toHaveLength(1);
            });
        }

        test('Delete with wrong confirmation shall fail with not-confirmed', async ({ api, adminUser }) => {
            const user = await api.testUsers.createGuest();

            const response = await api.auth.deleteUser(user.sid, 'definitely-not-my-name');
            expect(response).toHaveStatus(200);

            const text = await response.text();
            expect(getPageRedirectUrl(text)).toEqual(
                createUrl(api.auth.defaultRedirects.errorUrl, { errorType: 'auth-not-confirmed' })
            );
            expect(getPageProblem(text)).toEqual(
                expect.objectContaining({
                    type: 'auth-not-confirmed',
                    status: 409,
                    extension: null,
                    sensitive: null
                })
            );

            // Failed deletion shall not remove the user
            const searchResult = await api.user.searchIdentities(adminUser.sid, { userId: user.userId });
            expect(searchResult.identities).toHaveLength(1);
        });
    });

    test.describe('successful deletion', () => {
        test('Delete posted from an allowed origin shall succeed', async ({ api, adminUser }) => {
            const user = await api.testUsers.createGuest();
            const token = await api.auth.getCsrfToken(user.sid, 'delete-user');
            const url = new URL(api.auth.serviceUrl);
            const origin = `${url.protocol}//${url.hostname}:${url.port}`;

            const response = await api.auth
                .deleteUserRequest(user.sid, user.name, token)
                .withHeaders({ Origin: origin });
            expect(response).toHaveStatus(200);
            expect(getPageRedirectUrl(await response.text())).toEqual(api.auth.defaultRedirects.redirectUrl);

            const searchResult = await api.user.searchIdentities(adminUser.sid, { userId: user.userId });
            expect(searchResult.identities).toHaveLength(0);
        });

        test('Delete with correct confirmation shall redirect, clear session, invalidate token, and remove user', async ({
            api,
            adminUser
        }) => {
            const user = await api.testUsers.createGuest();
            const oldSid = user.sid;
            const oldTid = user.tid!;

            const response = await api.auth.deleteUser(user.sid, user.name);
            expect(response).toHaveStatus(200);

            const text = await response.text();
            expect(getPageRedirectUrl(text)).toEqual(api.auth.defaultRedirects.redirectUrl);
            expect(getPageProblem(text)).toBeNull();
            expect(response.cookies().sid).toBeClearCookie();

            // Existing session is invalidated
            const infoResponse = await api.user.getUserInfoRequest(oldSid, null);
            expect(infoResponse).toHaveStatus(401);

            // Token login fails with session expired
            const tokenResponse = await api.auth.loginWithTokenRequest(oldTid, null, null, null, null, null);
            expect(tokenResponse).toHaveStatus(200);
            const tokenText = await tokenResponse.text();
            expect(getPageRedirectUrl(tokenText)).toEqual(
                createUrl(api.auth.defaultRedirects.errorUrl, { errorType: 'auth-token-expired' })
            );
            expect(getPageProblem(tokenText)).toEqual(
                expect.objectContaining({
                    type: 'auth-token-expired',
                    status: 401
                })
            );
            expect(tokenResponse.cookies().sid).toBeClearCookie();

            // User no longer found by search
            const searchResult = await api.user.searchIdentities(adminUser.sid, { userId: user.userId });
            expect(searchResult.identities).toHaveLength(0);
        });
    });
});
