import { describe, expect, it, vi } from 'vitest';
import { createHttpOfficeRemoveApi } from './remove-http-api';

const OFFICE = '01a23558-7c62-7ecd-9035-3f02b2013fa2';

describe('createHttpOfficeRemoveApi', () => {
	it('POSTs an empty object to offices/{id}/remove and accepts the matching result', async () => {
		const submit = vi.fn().mockResolvedValue({
			status: 200,
			body: { result: { office_id: OFFICE, revoked_serials: ['ab'] } }
		});
		await createHttpOfficeRemoveApi({ http: { submit } }).removeOffice('org 1', OFFICE);
		expect(submit).toHaveBeenCalledWith(
			`/api/v1/organizations/org%201/offices/${OFFICE}/remove`,
			{}
		);
	});

	it.each([
		[403, 'not_authorized'],
		[404, 'not_found'],
		[409, 'conflict'],
		[400, 'invalid_request']
	])('maps a %i refusal by its code, not its message', async (status, code) => {
		const submit = vi.fn().mockResolvedValue({
			status,
			body: { error: { code, message: 'free text that must not matter' } }
		});
		await expect(
			createHttpOfficeRemoveApi({ http: { submit } }).removeOffice('org-1', OFFICE)
		).rejects.toMatchObject({ source: 'api', code });
	});

	it('falls back to the status when the body has no code', async () => {
		const submit = vi.fn().mockResolvedValue({ status: 403, body: {} });
		await expect(
			createHttpOfficeRemoveApi({ http: { submit } }).removeOffice('org-1', OFFICE)
		).rejects.toMatchObject({ code: 'not_authorized' });
	});

	it('reports an unconfirmed outcome as unavailable, for a lost reply or a result for another office', async () => {
		const lost = vi.fn().mockRejectedValue(new Error('network'));
		await expect(
			createHttpOfficeRemoveApi({ http: { submit: lost } }).removeOffice('org-1', OFFICE)
		).rejects.toMatchObject({ code: 'unavailable' });
		const other = vi.fn().mockResolvedValue({ status: 200, body: { result: { office_id: 'x' } } });
		await expect(
			createHttpOfficeRemoveApi({ http: { submit: other } }).removeOffice('org-1', OFFICE)
		).rejects.toMatchObject({ code: 'unavailable' });
	});
});
