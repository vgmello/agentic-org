import { expect, test, type Page } from '@playwright/test';
import { visit } from './ready';
import { shot } from './shot';
import { signInAsAdmin } from './web-session';
import { enterMockedOrganization } from './mock-organization';

async function open(page: Page, query = '') {
	await enterMockedOrganization(page);
	await expect(page).toHaveURL(/\/teams\/members$/);
	await visit(page, `/chat${query}`);
	await expect(page.getByRole('navigation', { name: 'Chat' })).toBeVisible();
}
const side = (page: Page) => page.getByRole('navigation', { name: 'Chat' });
const go = (page: Page, name: string) =>
	side(page).getByTestId('conversation-link').filter({ hasText: name }).first().click();

for (const panel of ['thread', 'members'] as const) {
	test(`CHAT-1/8 BUG-40: ${panel} overlays without squeezing the conversation at 960x640`, async ({
		page
	}) => {
		await open(page);
		await go(page, 'release-v1');
		if (panel === 'thread') await page.getByTestId('replies-link').first().click();
		else await page.getByRole('button', { name: 'Members', exact: true }).click();
		await page.setViewportSize({ width: 960, height: 640 });
		const pane = page.getByTestId(`${panel}-panel`);
		await expect(pane).toBeVisible();
		await shot(page, `chat-${panel}-minimum`);
		const composer = page
			.getByRole('region', { name: 'Conversation', exact: true, includeHidden: true })
			.getByTestId('composer');
		await expect.poll(async () => (await composer.boundingBox())?.width ?? 0).toBeGreaterThan(300);
		const bounds = await pane.boundingBox();
		expect(bounds).not.toBeNull();
		expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(960);
		expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(640);
		await pane.getByRole('button', { name: `Close ${panel}` }).click();
		await expect(pane).toBeHidden();
		const search = page.getByRole('searchbox', { name: 'Search chat' });
		const searchBounds = await search.boundingBox();
		expect(searchBounds!.x + searchBounds!.width).toBeLessThanOrEqual(960);
		await composer.fill('Still room to write');
		await composer.press('Control+Enter');
		await expect(page.getByTestId('message-list')).toContainText('Still room to write');
		await shot(page, `chat-${panel}-minimum-closed`);
	});
}

test('CHAT-5/6 BUG-41: stopped office keeps asks and approvals read-only everywhere', async ({
	page
}) => {
	await open(page, '?chat=offline');
	await expect(page.getByTestId('office-down')).toBeVisible();
	await go(page, 'atlas');
	const asks = page.getByTestId('ask-card');
	await expect(asks.first()).toBeVisible();
	for (const card of await asks.all()) {
		for (const button of await card.getByRole('button').all()) await expect(button).toBeDisabled();
	}
	await shot(page, 'chat-offline-conversation');
});

test('CHAT-7/8 BUG-42: incoming conversation and thread replies are in polite message logs', async ({
	page
}) => {
	await open(page);
	await go(page, 'Inês Duarte');
	const log = page.getByRole('log', { name: 'Messages', exact: true });
	await expect(log).toHaveAttribute('aria-live', 'polite');
	const composer = page.getByTestId('composer');
	await composer.fill('Could you help?');
	await composer.press('Control+Enter');
	await expect(log).toContainText('Sample reply');
	await expect(composer).toBeFocused();
	await shot(page, 'chat-announced-reply');
	await go(page, 'release-v1');
	await page.getByTestId('replies-link').first().click();
	const thread = page.getByTestId('thread-panel');
	const replies = thread.getByRole('log', { name: 'Thread messages' });
	await expect(replies).toHaveAttribute('aria-live', 'polite');
	await thread.getByTestId('composer').fill('An accessible thread reply');
	await thread.getByTestId('composer').press('Control+Enter');
	await expect(replies).toContainText('An accessible thread reply');
	await shot(page, 'chat-announced-thread-reply');
});

for (const action of ['option', 'reply', 'reject'] as const) {
	test(`CHAT-5 BUG-43: keyboard focus remains useful after ${action}`, async ({ page }) => {
		await open(page);
		await go(page, 'atlas');
		const card = page
			.getByTestId('ask-card')
			.filter({ hasText: action === 'reject' ? 'Publish the 0.2' : 'Block bug reports' });
		if (action !== 'option') {
			await card.getByRole('button', { name: action === 'reject' ? 'Reject…' : 'Reply…' }).click();
			await card.getByRole('textbox').fill('Please wait for the audit.');
		}
		const button = card.getByRole('button', {
			name: action === 'option' ? 'Yes, block' : action === 'reject' ? 'Reject' : 'Send reply',
			exact: true
		});
		await button.focus();
		await button.press('Enter');
		await expect(card.getByTestId('answered')).toBeVisible();
		await expect(card).toBeFocused();
		await shot(page, `chat-focus-${action}`);
	});
}

test('CHAT-14 BUG-43: keyboard Retry focuses the delivered message', async ({ page }) => {
	await open(page, '?chat=fail');
	await go(page, 'general');
	await page.getByTestId('composer').fill('Retry focus target');
	await page.getByTestId('composer').press('Control+Enter');
	const retry = page.getByRole('button', { name: 'Retry', exact: true });
	await expect(retry).toBeVisible();
	await retry.focus();
	await retry.press('Enter');
	await expect(page.getByTestId('not-delivered')).toHaveCount(0);
	const delivered = page.getByTestId('message').filter({ hasText: 'Retry focus target' });
	await expect(delivered).toHaveCount(1);
	await expect(delivered).toBeFocused();
	await shot(page, 'chat-focus-delivered');
});

test('CHAT-1/8/15 BUG-44: channel and thread survive Back, Forward and reload without losing mock parameters', async ({
	page
}) => {
	await open(page, '?chat=fail&surface=bridge');
	await go(page, 'general');
	await expect(page).toHaveURL(/c=c-general/);
	await go(page, 'release-v1');
	await expect(page).toHaveURL(/c=c-release-v1/);
	await page.getByTestId('replies-link').first().click();
	await expect(page).toHaveURL(/thread=/);
	const threadURL = page.url();
	await page.reload();
	await expect(page.getByTestId('conversation-title')).toHaveText('#release-v1');
	await expect(page.getByTestId('thread-panel')).toContainText('Storage is done');
	expect(new URL(page.url()).searchParams.get('chat')).toBe('fail');
	expect(new URL(page.url()).searchParams.get('surface')).toBe('bridge');
	await page.getByRole('button', { name: 'Close thread' }).click();
	await expect(page).not.toHaveURL(/thread=/);
	await page.goBack();
	await expect(page).toHaveURL(threadURL);
	await expect(page.getByTestId('thread-panel')).toBeVisible();
	await page.goBack();
	await expect(page.getByTestId('thread-panel')).toBeHidden();
	await page.goBack();
	await expect(page.getByTestId('conversation-title')).toHaveText('#general');
	await page.goForward();
	await expect(page.getByTestId('conversation-title')).toHaveText('#release-v1');
	await shot(page, 'chat-history-restored');
});

test('CHAT-2 BUG-45: editing a refused channel name clears its error and invalid state', async ({
	page
}) => {
	await open(page);
	await side(page).getByRole('button', { name: 'Add channel' }).click();
	const dialog = page.getByRole('dialog', { name: 'Add a channel' });
	const field = dialog.getByLabel('Name');
	await field.fill('General');
	await dialog.getByRole('button', { name: 'Add channel', exact: true }).click();
	await expect(dialog.getByRole('alert')).toContainText('already a channel');
	await expect(field).toHaveAttribute('aria-invalid', 'true');
	await field.fill('Release V2');
	await expect(dialog.getByRole('alert')).toHaveCount(0);
	await expect(field).not.toHaveAttribute('aria-invalid', 'true');
	await shot(page, 'chat-channel-error-cleared');
	await dialog.getByRole('button', { name: 'Add channel', exact: true }).click();
	await expect(page.getByTestId('conversation-title')).toHaveText('#release-v2');
});

test('CHAT-14 BUG-45: over-limit UTF-8 text stays in the composer with actionable advice', async ({
	page
}) => {
	await open(page);
	await go(page, 'general');
	const composer = page.getByTestId('composer');
	const text = 'é'.repeat(160000);
	await composer.fill(text);
	await composer.press('Control+Enter');
	await expect(composer).toHaveValue(text);
	await expect(page.getByRole('alert')).toContainText('Shorten it or attach it as a file');
	await expect(page.getByTestId('not-delivered')).toHaveCount(0);
	await expect(page.getByRole('button', { name: 'Retry', exact: true })).toHaveCount(0);
	await shot(page, 'chat-message-too-large');
	await composer.fill('Short enough now');
	await composer.press('Control+Enter');
	await expect(page.getByTestId('message-list')).toContainText('Short enough now');
});

test('CHAT-8 BUG-45: failed thread replies have inline Retry and Dismiss, preserving also-in-channel', async ({
	page
}) => {
	await open(page, '?chat=fail');
	await go(page, 'release-v1');
	await page.getByTestId('replies-link').first().click();
	const thread = page.getByTestId('thread-panel');
	const composer = thread.getByTestId('composer');
	await composer.fill('Keep this failed thread reply');
	await thread.getByLabel('Also send to #release-v1').check();
	await composer.press('Control+Enter');
	const failed = thread.getByTestId('message').filter({ hasText: 'Keep this failed thread reply' });
	await expect(failed.getByTestId('not-delivered')).toContainText("Couldn't deliver this message");
	await shot(page, 'chat-thread-delivery-failed');
	await failed.getByRole('button', { name: 'Retry', exact: true }).click();
	await expect(thread.getByTestId('not-delivered')).toHaveCount(0);
	await expect(
		thread.getByTestId('message').filter({ hasText: 'Keep this failed thread reply' })
	).toHaveCount(1);
	await expect(
		page
			.getByTestId('message-list')
			.getByTestId('message')
			.filter({ hasText: 'Keep this failed thread reply' })
	).toHaveCount(1);
	await shot(page, 'chat-thread-delivery-retried');
	await composer.fill('Dismiss this thread failure');
	await composer.press('Control+Enter');
	const dismissed = thread
		.getByTestId('message')
		.filter({ hasText: 'Dismiss this thread failure' });
	await expect(dismissed.getByTestId('not-delivered')).toBeVisible();
	await dismissed.getByRole('button', { name: 'Dismiss', exact: true }).click();
	await expect(dismissed).toHaveCount(0);
	await expect(page.getByTestId('message-list')).not.toContainText('Dismiss this thread failure');
});

test('CHAT-9 BUG-45: an unknown slash command is refused and kept for editing', async ({
	page
}) => {
	await open(page);
	await go(page, 'general');
	const composer = page.getByTestId('composer');
	await composer.fill('/frobnicate now');
	await composer.press('Control+Enter');
	await expect(composer).toHaveValue('/frobnicate now');
	await expect(page.getByText('No command /frobnicate.', { exact: true })).toBeVisible();
	await expect(page.getByTestId('message-list')).not.toContainText('/frobnicate now');
	await shot(page, 'chat-unknown-command');
});

test('CHAT-14/18 BUG-45: hand-off task references include a project key and render as chips', async ({
	page
}) => {
	await open(page);
	await go(page, 'release-v1');
	const card = page.getByTestId('handoff-card').filter({ hasText: 'review the store traits' });
	await expect(card.getByTestId('item-chip')).toHaveText('ac-T-12');
	await shot(page, 'chat-handoff-item-chip');
});

for (const check of ['name', 'contrast'] as const) {
	test(`CHAT-3 BUG-45: selected DM status has sufficient ${check}`, async ({ page }) => {
		await open(page);
		await go(page, 'Sam Okafor');
		const row = side(page).locator('[data-conversation="c-dm-sam"]');
		if (check === 'name') {
			await expect(row).toHaveAccessibleName('Sam Okafor, Working');
			return;
		}
		const colors = await row.getByTestId('dm-status').evaluate((el) => {
			const canvas = document.createElement('canvas');
			canvas.width = canvas.height = 1;
			const ctx = canvas.getContext('2d')!;
			const rgb = (color: string) => {
				ctx.clearRect(0, 0, 1, 1);
				ctx.fillStyle = color;
				ctx.fillRect(0, 0, 1, 1);
				const c = Array.from(ctx.getImageData(0, 0, 1, 1).data);
				return [c[0], c[1], c[2], c[3] / 255];
			};
			let background = [0, 0, 0];
			for (const node of [
				...Array.from(
					(function* (n: Element | null): Generator<Element> {
						while (n) {
							yield n;
							n = n.parentElement;
						}
					})(el)
				).reverse()
			]) {
				const c = rgb(getComputedStyle(node).backgroundColor);
				const a = c[3] ?? 1;
				background = background.map((v, i) => c[i] * a + v * (1 - a));
			}
			return { foreground: rgb(getComputedStyle(el).color), background };
		});
		const lum = (c: number[]) =>
			c
				.slice(0, 3)
				.map((v) => v / 255)
				.map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4))
				.reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
		const a = lum(colors.foreground),
			b = lum(colors.background);
		expect((Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)).toBeGreaterThanOrEqual(4.5);
		await shot(page, 'chat-dm-readable-status');
	});
}

test('CHAT-8 BUG-45: Escape closes the thread and returns focus to its opener', async ({
	page
}) => {
	await open(page);
	await go(page, 'release-v1');
	const opener = page.getByTestId('replies-link').first();
	await opener.focus();
	await opener.press('Enter');
	await expect(page.getByTestId('thread-panel')).toBeVisible();
	await page.keyboard.press('Escape');
	await expect(page.getByTestId('thread-panel')).toBeHidden();
	await expect(opener).toBeFocused();
	await shot(page, 'chat-thread-escape');
});

type HeldAnswer = { started: Promise<void>; release: () => void };

for (const movedOn of [false, true]) {
	test(`CHAT-5 BUG-43: a delayed refused answer ${movedOn ? 'preserves moved focus' : 'keeps focus for correction or retry'}`, async ({
		page
	}) => {
		await open(page);
		await go(page, 'atlas');
		await page.evaluate(async () => {
			const path = '/e2e/fakes/modules/messaging.ts';
			const { chatApi } = await import(path);
			const command = chatApi.command.bind(chatApi);
			let started!: () => void;
			let release!: () => void;
			const began = new Promise<void>((resolve) => (started = resolve));
			const gate = new Promise<void>((resolve) => (release = resolve));
			(window as typeof window & { __heldChatAnswer: HeldAnswer }).__heldChatAnswer = {
				started: began,
				release
			};
			chatApi.command = async (id: string, call: { method: string }) => {
				if (call.method === 'chat.answer') {
					chatApi.command = command;
					started();
					await gate;
					throw new Error('Answer was refused. Try again.');
				}
				return command(id, call);
			};
		});
		const card = page.getByTestId('ask-card').filter({ hasText: 'Block bug reports' });
		const answer = card.getByRole('button', { name: 'Yes, block', exact: true });
		await answer.focus();
		await answer.press('Enter');
		await page.evaluate(
			() => (window as typeof window & { __heldChatAnswer: HeldAnswer }).__heldChatAnswer.started
		);
		await expect(answer).toBeDisabled();
		if (movedOn) await page.getByRole('searchbox', { name: 'Search chat' }).focus();
		await page.evaluate(() =>
			(window as typeof window & { __heldChatAnswer: HeldAnswer }).__heldChatAnswer.release()
		);
		await expect(card.getByRole('alert')).toHaveText('Answer was refused. Try again.');
		await expect(
			movedOn ? page.getByRole('searchbox', { name: 'Search chat' }) : answer
		).toBeFocused();
		await shot(page, movedOn ? 'chat-answer-refused-moved-focus' : 'chat-answer-refused-focus');
		await answer.focus();
		await answer.press('Enter');
		await expect(card.getByTestId('answered')).toBeVisible();
	});
}

test(
	'TASK-98.5: a linked Chat thread outside the ordinary history window accepts a thread reply',
	{ tag: '@webkit' },
	async ({ page }) => {
		await open(page);
		await go(page, 'atlas');
		const otherMessage = await page
			.getByRole('log', { name: 'Messages', exact: true })
			.getByTestId('message')
			.first()
			.getAttribute('data-id');
		expect(otherMessage).toBeTruthy();
		await go(page, 'release-v1');
		const root = '@sam your part and status for Phase 1, please.';
		await page.getByTestId('message').filter({ hasText: root }).getByTestId('replies-link').click();
		await expect(page).toHaveURL(/[?&]thread=/);
		const target = new URL(page.url());
		target.searchParams.set('chat', 'older-thread');
		target.searchParams.set('m', otherMessage!);
		const initial = new URL(target);
		initial.searchParams.delete('thread');
		initial.searchParams.delete('m');
		await visit(page, initial.pathname + initial.search);
		await expect(page.getByTestId('composer')).toBeVisible();
		await expect(page.getByTestId('message').filter({ hasText: root })).toHaveCount(0);
		await page.evaluate((href) => {
			const mock = window as Window & {
				__mockLinkedChatReady?: Promise<void>;
				releaseLinkedChat?: () => void;
			};
			mock.__mockLinkedChatReady = new Promise((resolve) => (mock.releaseLinkedChat = resolve));
			const link = document.createElement('a');
			link.href = href;
			link.textContent = 'Open linked older thread';
			document.querySelector('main')?.prepend(link);
		}, target.pathname + target.search);
		await page.getByRole('link', { name: 'Open linked older thread' }).click();
		await expect(page.getByTestId('chat-thread-loading')).toBeVisible();
		await expect(page.getByTestId('chat-thread-unavailable')).toHaveCount(0);
		await expect(page.getByTestId('composer')).toHaveCount(0);
		await page.evaluate(() =>
			(window as Window & { releaseLinkedChat?: () => void }).releaseLinkedChat?.()
		);

		const thread = page.getByTestId('thread-panel');
		await expect(thread).toContainText(root);
		await expect(thread.getByRole('log', { name: 'Thread messages' })).toContainText(
			'Storage is done.'
		);
		const composer = thread.getByTestId('composer');
		await composer.fill('Replying in this older thread');
		await composer.press('Control+Enter');
		await expect(thread.getByRole('log', { name: 'Thread messages' })).toContainText(
			'Replying in this older thread'
		);
		await expect(page.getByRole('log', { name: 'Messages', exact: true })).not.toContainText(
			'Replying in this older thread'
		);
	}
);

test('TASK-98.5: an unavailable Chat thread never falls back to the main composer', async ({
	page
}) => {
	await open(page);
	await go(page, 'release-v1');
	await expect(page).toHaveURL(/[?&]c=/);
	const target = new URL(page.url());
	target.searchParams.set('thread', 'older-root-outside-the-snapshot');
	await visit(page, target.pathname + target.search);

	const notice = page.getByTestId('chat-thread-unavailable');
	await expect(notice).toContainText('This thread is unavailable.');
	await expect(page.getByTestId('composer')).toHaveCount(0);
	await notice.getByRole('button', { name: 'Continue in conversation' }).click();
	await expect(page).not.toHaveURL(/[?&]thread=/);
	await expect(page.getByTestId('composer')).toBeVisible();

	target.searchParams.set('c', 'unavailable-conversation');
	await visit(page, target.pathname + target.search);
	await expect(notice).toContainText('This thread is unavailable.');
	await expect(notice.getByRole('button', { name: 'Continue in conversation' })).toHaveCount(0);
	await expect(page.getByTestId('composer')).toHaveCount(0);
	await expect(page).toHaveURL(target.href);
});

type OfficeHistoryMode =
	'recent' | 'older' | 'older-snoozed' | 'retry' | 'denied' | 'omitted' | 'inventory-refused';

async function openOfficeHistory(page: Page, mode: OfficeHistoryMode, query = '') {
	await page.clock.install();
	await open(page, query);
	await go(page, 'release-v1');
	await expect(page).toHaveURL(/[?&]c=/);
	const conversation = new URL(page.url()).searchParams.get('c')!;
	await page.evaluate(
		async ({ conversation, mode }) => {
			const fakePath = '/e2e/fakes/modules/messaging.ts';
			const adapterPath = '/src/lib/modules/messaging/http-api.ts';
			const authPath = '/src/lib/platform/auth/app-session.svelte.ts';
			const [{ chatApi }, { createHttpChatApi }, { appSession }] = await Promise.all([
				import(fakePath),
				import(adapterPath),
				import(authPath)
			]);
			const control = { mode, linkedReads: 0, siblingFails: false };
			let members: string[] = [];
			(window as Window & { officeHistory?: typeof control }).officeHistory = control;
			const sibling = 'chat-history-sibling';
			const dated = { created_at: '2026-11-25T13:00:00Z' };
			const root = {
				...dated,
				id: 'm-history-root',
				thread_id: 'm-history-root',
				conversation_id: conversation,
				body: 'Original release discussion',
				attachments: [
					{
						id: 'document-1',
						filename: 'release-evidence.pdf',
						mime_type: 'application/pdf',
						byte_count: 21
					}
				]
			};
			const reply = {
				...dated,
				id: 'm-history-reply',
				conversation_id: conversation,
				thread_id: root.id,
				also_in_channel: true,
				reply_to: root.id,
				body: 'Visible reply also sent to the channel'
			};
			const ok = (result: unknown) => ({ status: 200, body: { result } });
			const adapter = createHttpChatApi({
				http: {
					read: async (path: string) => {
						if (!path.endsWith('/conversations')) return ok({ channels: [] });
						if (control.mode === 'inventory-refused') return { status: 403, body: {} };
						return ok({
							conversations: [
								{
									id: conversation,
									kind: 'channel',
									name: 'release-v1',
									is_member: true,
									members,
									read_at: '2026-11-26T00:00:00Z'
								},
								{
									id: sibling,
									kind: 'channel',
									name: 'other-history',
									is_member: true,
									members,
									read_at: '2026-11-26T00:00:00Z'
								}
							].filter(({ id }) => control.mode !== 'omitted' || id !== conversation)
						});
					},
					submit: async (
						_path: string,
						input: {
							conversation: string;
							thread_id?: string;
							cursor?: number;
							headers_only?: boolean;
						},
						signal?: AbortSignal
					) => {
						if (input.headers_only) return appSession.controller().submit(_path, input, signal);
						if (input.conversation === sibling) {
							if (control.siblingFails || control.mode === 'denied' || control.mode === 'omitted')
								return {
									status: 503,
									body: {
										error: {
											code: 'unavailable',
											message: 'Independent history temporarily unavailable.'
										}
									}
								};
							return ok({
								messages: [
									{
										...dated,
										id: 'm-history-other',
										conversation_id: sibling,
										body: 'Independent conversation history'
									}
								]
							});
						}
						if (control.mode === 'denied') return { status: 403, body: {} };
						if (input.thread_id === root.id) {
							control.linkedReads++;
							if (control.mode === 'older-snoozed') {
								if (!input.cursor) return ok({ messages: [reply], next_cursor: 90 });
								const older = {
									...reply,
									id: 'm-snoozed-old-reply',
									also_in_channel: false,
									reply_to: reply.id,
									body: 'Original snoozed reply',
									attachments: [
										{
											id: 'nested-reply-document',
											filename: 'nested-reply.pdf',
											mime_type: 'application/pdf',
											byte_count: 21
										}
									]
								};
								return ok({ messages: [root, older] });
							}
							return control.mode === 'retry'
								? {
										status: 503,
										body: { error: { code: 'unavailable', message: 'Office is temporarily busy.' } }
									}
								: ok({ messages: [root, reply] });
						}
						return ok({ messages: control.mode === 'recent' ? [root, reply] : [reply] });
					}
				}
			});
			const original: typeof import('../src/lib/modules/messaging/api').chatApi.snapshot =
				chatApi.snapshot.bind(chatApi);
			const snapshotWithMembers: typeof original = async (...args) => {
				if (!members.length) {
					const initial = await original(args[0], args[1]);
					members =
						initial.state.conversations.find((item) => item.id === conversation)?.members ?? [];
				}
				return adapter.snapshot(...args);
			};
			chatApi.snapshot = snapshotWithMembers;
			chatApi.status = adapter.status.bind(adapter);
			chatApi.subscribeConversationDenials = adapter.subscribeConversationDenials;
			chatApi.resolveMessageLink = adapter.resolveMessageLink;
		},
		{ conversation, mode }
	);
	await page.clock.fastForward(30_000);
	await page.evaluate(() => {
		Object.defineProperty(document, 'visibilityState', { value: 'visible', configurable: true });
		document.dispatchEvent(new Event('visibilitychange'));
	});
	await expect(
		page.getByText('Visible reply also sent to the channel', { exact: true })
	).toBeVisible();
}

function setOfficeHistory(page: Page, mode: OfficeHistoryMode, siblingFails = false) {
	return page.evaluate(
		(next) => {
			const { officeHistory } = window as Window & { officeHistory: typeof next };
			Object.assign(officeHistory, next);
		},
		{ mode, siblingFails }
	);
}

async function openVisibleReply(page: Page) {
	const row = page
		.getByTestId('message')
		.filter({ hasText: 'Visible reply also sent to the channel' });
	await row.hover();
	await row.getByRole('button', { name: 'Reply in thread' }).click();
}

test('CHAT-STALE-THREAD: denied refresh withdraws the open thread and retains unrelated Chat history', async ({
	page
}) => {
	await openOfficeHistory(page, 'recent');
	await openVisibleReply(page);
	const thread = page.getByTestId('thread-panel');
	await expect(thread).toContainText('Original release discussion');
	await expect(thread.getByText('release-evidence.pdf')).toBeVisible();
	await expect(thread.getByTestId('composer')).toBeVisible();
	await expect(page).toHaveURL(/[?&]thread=m-history-root/);
	const href = page.url();

	await setOfficeHistory(page, 'denied');
	await page.clock.fastForward(30_000);
	const unavailable = page.getByTestId('chat-thread-unavailable');
	await expect(unavailable).toBeVisible();
	await expect(unavailable.getByRole('button', { name: 'Continue in conversation' })).toHaveCount(
		0
	);
	await expect(page).toHaveURL(href);
	await expect(thread).toHaveCount(0);
	await expect(page.getByText('release-evidence.pdf')).toHaveCount(0);
	await expect(page.getByTestId('composer')).toHaveCount(0);
	await go(page, 'other-history');
	await expect(page.getByText('Independent conversation history')).toBeVisible();
});

test('CHAT-DELIVERY-REVOCATION: checking delivery withdraws the open thread after a history 403', async ({
	page
}) => {
	await openOfficeHistory(page, 'recent', '?chat=fail');
	await go(page, 'other-history');
	await expect(page.getByText('Independent conversation history')).toBeVisible();
	await go(page, 'release-v1');
	await openVisibleReply(page);
	const thread = page.getByTestId('thread-panel');
	await expect(thread.getByText('release-evidence.pdf')).toBeVisible();
	// Fail the automatic status check once so the row surfaces manual Check status before revocation.
	await page.evaluate(async () => {
		const fakePath = '/e2e/fakes/modules/messaging.ts';
		const { chatApi } = await import(fakePath);
		const originalStatus = chatApi.status.bind(chatApi);
		let dropped = false;
		chatApi.status = async (orgId: string, changeId: string) => {
			if (!dropped) {
				dropped = true;
				throw { source: 'api', code: 'unavailable', message: 'Temporary check drop.' };
			}
			return originalStatus(orgId, changeId);
		};
	});
	const composer = thread.getByTestId('composer');
	await composer.fill('Still waiting for the send receipt');
	await composer.press('Control+Enter');
	const checkStatus = thread.getByRole('button', { name: 'Check status', exact: true });
	await expect(checkStatus).toBeVisible();
	const href = page.url();

	await setOfficeHistory(page, 'denied');
	await checkStatus.click();
	await expect(page.getByTestId('chat-thread-unavailable')).toBeVisible();
	await expect(page).toHaveURL(href);
	await expect(thread).toHaveCount(0);
	await expect(page.getByText('release-evidence.pdf')).toHaveCount(0);
	await expect(page.getByTestId('composer')).toHaveCount(0);
	await expect(page.getByText('Still waiting for the send receipt')).toHaveCount(0);
	await go(page, 'other-history');
	await expect(page.getByText('Independent conversation history')).toBeVisible();
});

test('SNOOZED-THREAD-LINK: Inbox opens a reply older than both initial Chat pages', async ({
	page
}) => {
	await openOfficeHistory(page, 'older-snoozed');
	const conversation = new URL(page.url()).searchParams.get('c')!;
	await page.evaluate(async (conversationId) => {
		const fakePath = '/e2e/fakes/modules/inbox.ts';
		const adapterPath = '/src/lib/modules/inbox/http-api.ts';
		const [{ inboxApi }, { createHttpInboxApi }] = await Promise.all([
			import(fakePath),
			import(adapterPath)
		]);
		const ok = (result: unknown) => ({ status: 200, body: { result } });
		const adapter = createHttpInboxApi({
			http: {
				read: async () => ok({ items: [] }),
				submit: async (path: string) =>
					path.endsWith('/chat/inbox')
						? ok({
								items: [
									{
										id: 'm-snoozed-old-reply',
										conversation_id: conversationId,
										thread_id: 'm-history-root',
										subject: 'Original snoozed reply',
										state: 'snoozed',
										created_at: '2026-11-25T13:00:00Z',
										snoozed_until: '2030-01-01T10:00:00Z'
									}
								]
							})
						: { status: 404, body: {} }
			}
		});
		inboxApi.list = adapter.list;
	}, conversation);
	await page.getByRole('navigation', { name: 'Main' }).getByRole('link', { name: /Inbox/ }).click();
	const categories = page.getByRole('group', { name: 'Inbox categories' });
	await categories.getByRole('button', { name: 'More' }).click();
	await page.getByRole('menuitemradio', { name: /^Snoozed\s+1$/ }).click();
	await expect(page.getByRole('heading', { name: 'Original snoozed reply' })).toBeVisible();
	const link = page.getByRole('link', { name: 'Open in Chat' });
	const target = `/chat?c=${conversation}&m=m-snoozed-old-reply&thread=m-history-root`;
	await expect(link).toHaveAttribute('href', target);
	await link.click();
	await expect(page).toHaveURL(new URL(target, page.url()).href);
	const thread = page.getByTestId('thread-panel');
	await expect(thread).toContainText('Original release discussion');
	await expect(thread).toContainText('Original snoozed reply');
	await expect(thread.getByText('nested-reply.pdf')).toBeVisible();
	await expect(thread.getByText('release-evidence.pdf')).toBeVisible();
});

test('CHAT-THREAD-NAVIGATION: opening a visible reply promptly fetches its older root', async ({
	page
}) => {
	await openOfficeHistory(page, 'older');
	await expect(page.getByText('Original release discussion', { exact: true })).toHaveCount(0);
	await openVisibleReply(page);
	await expect(page).toHaveURL(/[?&]thread=m-history-root/);
	const thread = page.getByTestId('thread-panel');
	await expect(thread).toContainText('Original release discussion', { timeout: 5000 });
	await expect(thread.getByText('release-evidence.pdf')).toBeVisible();
	expect(
		await page.evaluate(
			() =>
				(window as Window & { officeHistory: { linkedReads: number } }).officeHistory.linkedReads
		)
	).toBe(1);
});

test('CHAT-THREAD-NAVIGATION: a message link loads the older root behind its reply anchor', async ({
	page
}) => {
	await openOfficeHistory(page, 'older');
	await expect(page.getByText('Original release discussion', { exact: true })).toHaveCount(0);
	const href = new URL(page.url());
	href.searchParams.set('m', 'm-history-reply');
	href.searchParams.set('source', 'snoozed');
	await page.evaluate((target) => {
		const link = document.createElement('a');
		link.href = target;
		link.textContent = 'Open snoozed reply';
		document.querySelector('main')?.prepend(link);
	}, href.pathname + href.search);
	await page.getByRole('link', { name: 'Open snoozed reply' }).click();
	await expect(page.getByTestId('thread-panel')).toContainText('Original release discussion', {
		timeout: 5000
	});
	await expect
		.poll(() => Object.fromEntries(new URL(page.url()).searchParams))
		.toMatchObject({
			c: href.searchParams.get('c'),
			m: 'm-history-reply',
			source: 'snoozed',
			thread: 'm-history-root'
		});
});

test('CHAT-THREAD-RETRY: a transient linked read can retry without opening the main composer', async ({
	page
}) => {
	await openOfficeHistory(page, 'retry');
	await openVisibleReply(page);
	const issue = page.getByTestId('chat-thread-retry');
	await expect(issue).toContainText('Office is temporarily busy.');
	await expect(page.getByTestId('chat-thread-unavailable')).toHaveCount(0);
	await expect(page.getByTestId('composer')).toHaveCount(0);
	const href = page.url();
	expect(href).toContain('thread=m-history-root');
	await setOfficeHistory(page, 'older');
	await issue.getByRole('button', { name: 'Retry' }).click();
	await expect(page).toHaveURL(href);
	await expect(page.getByTestId('thread-panel').getByTestId('composer')).toBeVisible();
	await expect(issue).toHaveCount(0);
});

test('CHAT-REVOKED-LISTING: an omitted conversation is withdrawn despite an unrelated 503', async ({
	page
}) => {
	await openOfficeHistory(page, 'recent');
	await openVisibleReply(page);
	const thread = page.getByTestId('thread-panel');
	await expect(thread.getByText('release-evidence.pdf')).toBeVisible();
	await expect(thread.getByTestId('composer')).toBeVisible();
	await expect(page).toHaveURL(/[?&]thread=m-history-root/);
	const href = page.url();

	await setOfficeHistory(page, 'omitted');
	await page.clock.fastForward(30_000);
	const unavailable = page.getByTestId('chat-thread-unavailable');
	await expect(unavailable).toBeVisible();
	await expect(unavailable.getByRole('button', { name: 'Continue in conversation' })).toHaveCount(
		0
	);
	await expect(page).toHaveURL(href);
	await expect(thread).toHaveCount(0);
	await expect(page.getByText('release-evidence.pdf')).toHaveCount(0);
	await expect(page.getByTestId('composer')).toHaveCount(0);
	await go(page, 'other-history');
	await expect(page.getByText('Independent conversation history')).toBeVisible();
});

test('CHAT-INVENTORY-REFUSAL: Office refusal removes a mounted thread and its file', async ({
	page
}) => {
	await openOfficeHistory(page, 'recent');
	await openVisibleReply(page);
	const thread = page.getByTestId('thread-panel');
	await expect(thread.getByText('release-evidence.pdf')).toBeVisible();
	const href = page.url();

	await setOfficeHistory(page, 'inventory-refused');
	await page.clock.fastForward(30_000);
	await expect(page.getByTestId('chat-thread-unavailable')).toBeVisible();
	await expect(thread).toHaveCount(0);
	await expect(page.getByText('release-evidence.pdf')).toHaveCount(0);
	await expect(page.getByTestId('composer')).toHaveCount(0);
	await expect(page).toHaveURL(href);
	await shot(page, 'chat-inventory-refused');
});

test('CHAT-LINKED-THREAD-ISOLATION: linked Retry works while unrelated history returns 503', async ({
	page
}) => {
	await openOfficeHistory(page, 'older');
	await setOfficeHistory(page, 'retry', true);
	await openVisibleReply(page);
	const issue = page.getByTestId('chat-thread-retry');
	await expect(issue).toContainText('Office is temporarily busy.');
	await expect(page.getByTestId('composer')).toHaveCount(0);
	const href = page.url();

	await setOfficeHistory(page, 'older', true);
	await issue.getByRole('button', { name: 'Retry' }).click();
	await expect(page.getByTestId('thread-panel')).toContainText('Original release discussion');
	await expect(page).toHaveURL(href);
	await go(page, 'other-history');
	await expect(page.getByText('Independent conversation history')).toBeVisible();
	await expect(page.getByTestId('chat-history-error')).toContainText(
		'Independent history temporarily unavailable.'
	);
});

test('CHAT-13/15 BUG-44: opening a search result uses its destination thread', async ({ page }) => {
	await open(page);
	await go(page, 'release-v1');
	await page.getByTestId('replies-link').first().click();
	await expect(page).toHaveURL(/thread=/);
	await page.getByRole('searchbox', { name: 'Search chat' }).fill('Delivered');
	const result = page
		.getByTestId('message-list')
		.getByTestId('message')
		.filter({ hasText: 'Delivered: the offices screen' });
	const messageId = await result.getAttribute('data-id');
	await result.getByRole('button', { name: 'Open in conversation' }).click();
	await expect(page.getByTestId('thread-panel')).toBeHidden();
	await expect.poll(() => new URL(page.url()).searchParams.get('m')).toBe(messageId);
	await expect(page).not.toHaveURL(/thread=/);
	await shot(page, 'chat-search-result-no-stale-thread');
	// A reply still opens its own thread, rather than losing legitimate message links.
	await page.getByRole('searchbox', { name: 'Search chat' }).fill('Storage is done');
	await page
		.getByTestId('message-list')
		.getByRole('button', { name: 'Open in conversation' })
		.click();
	await expect(page.getByTestId('thread-panel')).toContainText('Storage is done');
	await shot(page, 'chat-search-result-reply-thread');
});

test('CHAT-ANCHOR-RELOAD: exact message links keep the composer closed without the reply', async ({
	page
}) => {
	await open(page);
	await go(page, 'release-v1');
	await page.getByTestId('replies-link').first().click();
	const thread = page.getByTestId('thread-panel');
	await expect(thread.getByTestId('composer')).toBeVisible();

	const href = new URL(page.url());
	href.searchParams.set('m', 'reply-outside-the-window');
	href.searchParams.set('focus', 'message');
	await visit(page, href.pathname + href.search);
	await page.reload();
	const unavailable = page.getByTestId('chat-thread-unavailable');
	await expect(unavailable).toBeVisible();
	await expect(thread).toHaveCount(0);
	await expect(page.getByTestId('composer')).toHaveCount(0);
	await expect(page).toHaveURL(href.href);
	await unavailable.getByRole('button', { name: 'Continue in conversation' }).click();
	await expect(page.getByTestId('composer')).toBeVisible();
	await expect(page).not.toHaveURL(/[?&]focus=/);

	href.searchParams.delete('focus');
	await visit(page, href.pathname + href.search);
	await expect(thread.getByTestId('composer')).toBeVisible();
	await expect(page).toHaveURL(href.href);
});

test('CHAT-OFF-WINDOW-MESSAGE-ANCHOR: an older message-only URL waits for authorized history', async ({
	page
}) => {
	await signInAsAdmin(page);
	await openOfficeHistory(page, 'older-snoozed');
	const conversationId = new URL(page.url()).searchParams.get('c')!;
	const target = 'm-snoozed-old-reply';
	let first = true;
	const headers = Promise.withResolvers<void>();
	await page.route('**/chat/messages/list', async (route) => {
		const request = route.request();
		expect(request.headers()['x-org-session-proof']).toBeTruthy();
		const input = request.postDataJSON();
		expect(input.headers_only).toBe(true);
		if (input.thread_id === 'withdrawn-message') {
			await route.fulfill({ status: 404, json: { error: { code: 'not_found' } } });
			return;
		}
		if (input.thread_id === target) {
			expect(input).not.toHaveProperty('conversation');
			if (first) {
				first = false;
				await route.fulfill({ status: 503, json: { error: { code: 'unavailable' } } });
			} else {
				await route.fulfill({
					json: { result: { conversation_id: conversationId, messages: [] } }
				});
			}
			return;
		}
		expect(input.conversation).toBe(conversationId);
		if (!input.cursor) {
			await route.fulfill({
				json: { result: { conversation_id: conversationId, messages: [], next_cursor: 90 } }
			});
			return;
		}
		expect(input.cursor).toBe(90);
		await headers.promise;
		await route.fulfill({
			json: {
				result: {
					conversation_id: conversationId,
					messages: [{ id: target, thread_id: 'm-history-root', reply_to: 'm-history-reply' }]
				}
			}
		});
	});
	const openAnchor = async (id: string) => {
		await page.evaluate((message) => {
			const link = document.createElement('a');
			link.href = `/chat?m=${message}&source=inbox`;
			document.querySelector('[data-testid="anchor-test-link"]')?.remove();
			link.dataset.testid = 'anchor-test-link';
			link.textContent = 'Open message-only link';
			document.querySelector('main')?.prepend(link);
		}, id);
		await page.getByTestId('anchor-test-link').click();
	};
	await openAnchor(target);
	const linkStatus = page.getByTestId('chat-message-link');
	await expect(linkStatus).toContainText('Could not open this message.');
	await expect(page.getByTestId('composer')).toHaveCount(0);
	await linkStatus.getByRole('button', { name: 'Retry' }).click();
	await expect(linkStatus).toContainText('Opening message…');
	await expect(page.getByTestId('composer')).toHaveCount(0);
	await page.getByRole('searchbox', { name: 'Search chat' }).fill('history');
	await expect(page).toHaveURL(/[?&]q=history/);
	headers.resolve();
	await expect
		.poll(() => Object.fromEntries(new URL(page.url()).searchParams))
		.toMatchObject({
			c: conversationId,
			m: target,
			thread: 'm-history-root',
			focus: 'message',
			source: 'inbox',
			q: 'history'
		});
	await expect(page.getByTestId('thread-panel').getByText('nested-reply.pdf')).toBeVisible();

	await openAnchor('withdrawn-message');
	await expect(linkStatus).toContainText('This message is unavailable.');
	await expect(page.getByTestId('thread-panel')).toHaveCount(0);
	await expect(page.getByTestId('composer')).toHaveCount(0);

	await setOfficeHistory(page, 'older-snoozed', true);
	await page.getByRole('navigation', { name: 'Main' }).getByRole('link', { name: /Inbox/ }).click();
	await expect(page).toHaveURL(/\/inbox$/);
	await openAnchor(target);
	await expect(page.getByTestId('thread-panel').getByText('nested-reply.pdf')).toBeVisible();
});
