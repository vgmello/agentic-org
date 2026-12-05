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
