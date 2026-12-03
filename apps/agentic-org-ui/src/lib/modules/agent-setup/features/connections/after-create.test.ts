import { describe, expect, it, vi } from 'vitest';
import { afterCreate } from './after-create';

describe('afterCreate', () => {
	it('reloads the connections once the wizard has succeeded', () => {
		const reload = vi.fn();
		afterCreate({ reload });
		expect(reload).toHaveBeenCalledTimes(1);
	});
});
