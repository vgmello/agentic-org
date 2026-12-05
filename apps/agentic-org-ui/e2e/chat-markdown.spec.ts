import AxeBuilder from '@axe-core/playwright';
import { expect, test } from '@playwright/test';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';
import { shot } from './shot';

test(
	'T-A788: Chat renders ATX headings (#-####), ordered lists, hr and fenced code lang cleanly in Ocean dark and Report light',
	{ tag: '@webkit' },
	async ({ page }) => {
		await page.setViewportSize({ width: 1280, height: 900 });
		await enterMockedOrganization(page);
		await expect(page).toHaveURL(/\/teams\/members$/);
		await visit(page, '/chat?c=c-general');
		await expect(page.getByTestId('conversation-title')).toHaveText('#general');

		const body = [
			'# Release Summary',
			'## Checklist for **T-A788**',
			'### Verification Steps',
			'#### Notes',
			'1. Parse headings and ordered lists',
			'2) Render horizontal rules and `data-lang`',
			'---',
			'```ts',
			'const ready = true;',
			'```'
		].join('\n');

		const composer = page.getByTestId('composer');
		await composer.fill(body);
		await composer.press('Control+Enter');

		const message = page.getByTestId('message').filter({ hasText: 'Release Summary' }).last();
		await expect(message).toBeVisible();
		await expect(message.locator('h3[data-md-heading="1"]')).toHaveText('Release Summary');
		await expect(message.locator('h4[data-md-heading="2"]')).toContainText('Checklist for T-A788');
		await expect(message.locator('h5[data-md-heading="3"]')).toHaveText('Verification Steps');
		await expect(message.locator('h6[data-md-heading="4"]')).toHaveText('Notes');
		await expect(message).not.toContainText('### Verification Steps');
		await expect(message.locator('ol > li')).toHaveCount(2);
		await expect(message.locator('hr')).toBeVisible();
		await expect(message.locator('pre[data-lang="ts"]')).toHaveText('const ready = true;');

		await message.scrollIntoViewIfNeeded();
		const darkAxe = await new AxeBuilder({ page })
			.include('[data-testid="message-list"]')
			.exclude('[data-testid="reaction"]')
			.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
			.analyze();
		expect(darkAxe.violations).toEqual([]);
		await shot(page, 't-a788-chat-markdown-dark', { context: message });

		await page.evaluate(() => {
			document.documentElement.setAttribute('data-ui-theme', 'report');
			document.documentElement.classList.remove('dark');
		});
		const lightAxe = await new AxeBuilder({ page })
			.include('[data-testid="message-list"]')
			.exclude('[data-testid="reaction"]')
			.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
			.analyze();
		expect(lightAxe.violations).toEqual([]);
		await shot(page, 't-a788-chat-markdown-light', { context: message });
	}
);

test('T-A834: Markdown code blocks show top-right Copy button, copy exact code with timed feedback, and pass WCAG 2.1 AA in Ocean dark and Report light', async ({
	page
}) => {
	await page.addInitScript(() => {
		(window as unknown as { __copiedTexts?: string[] }).__copiedTexts = [];
		Object.defineProperty(navigator, 'clipboard', {
			configurable: true,
			value: {
				writeText: async (text: string) => {
					(window as unknown as { __copiedTexts: string[] }).__copiedTexts.push(text);
				}
			}
		});
	});

	await page.setViewportSize({ width: 1280, height: 900 });
	await enterMockedOrganization(page);
	await visit(page, '/chat?c=c-general');
	await expect(page.getByTestId('conversation-title')).toHaveText('#general');

	const body = [
		'Run these snippets:',
		'```bash',
		'agent-os task inspect --task T-A834',
		'```',
		'```',
		'plain one-liner',
		'```'
	].join('\n');

	const composer = page.getByTestId('composer');
	await composer.fill(body);
	await composer.press('Control+Enter');

	const message = page.getByTestId('message').filter({ hasText: 'Run these snippets:' }).last();
	await expect(message).toBeVisible();

	const blocks = message.getByTestId('code-block');
	await expect(blocks).toHaveCount(2);

	const bashBlock = blocks.nth(0);
	await expect(bashBlock.getByTestId('code-block-lang')).toHaveText('bash');
	await expect(bashBlock.locator('pre[data-lang="bash"]')).toHaveText(
		'agent-os task inspect --task T-A834'
	);

	const copyBtn = bashBlock.getByRole('button', { name: 'Copy code' });
	await expect(copyBtn).toBeVisible();
	await copyBtn.click();
	await expect(copyBtn).toHaveAttribute('data-copy-state', 'copied');
	await expect(bashBlock.getByTestId('code-block-status')).toContainText('Copied');
	await expect
		.poll(() =>
			page.evaluate(() => (window as unknown as { __copiedTexts?: string[] }).__copiedTexts ?? [])
		)
		.toEqual(['agent-os task inspect --task T-A834']);

	// Feedback resets automatically after ~1.5s.
	await expect(copyBtn).toHaveAttribute('data-copy-state', 'idle', { timeout: 3000 });

	// Unlabelled block also copies cleanly without overlapping text.
	const plainBlock = blocks.nth(1);
	await expect(plainBlock.getByTestId('code-block-lang')).toHaveCount(0);
	const plainCopyBtn = plainBlock.getByRole('button', { name: 'Copy code' });
	await plainCopyBtn.focus();
	await plainCopyBtn.press('Enter');
	await expect(plainCopyBtn).toHaveAttribute('data-copy-state', 'copied');
	await expect
		.poll(() =>
			page.evaluate(() => (window as unknown as { __copiedTexts?: string[] }).__copiedTexts ?? [])
		)
		.toEqual(['agent-os task inspect --task T-A834', 'plain one-liner']);

	await message.scrollIntoViewIfNeeded();
	const darkAxe = await new AxeBuilder({ page })
		.include('[data-testid="message-list"]')
		.exclude('[data-testid="reaction"]')
		.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
		.analyze();
	expect(darkAxe.violations).toEqual([]);
	await shot(page, 't-a834-code-copy-dark', { context: message });

	await page.evaluate(() => {
		document.documentElement.setAttribute('data-ui-theme', 'report');
		document.documentElement.classList.remove('dark');
	});
	const lightAxe = await new AxeBuilder({ page })
		.include('[data-testid="message-list"]')
		.exclude('[data-testid="reaction"]')
		.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
		.analyze();
	expect(lightAxe.violations).toEqual([]);
	await shot(page, 't-a834-code-copy-light', { context: message });
});
