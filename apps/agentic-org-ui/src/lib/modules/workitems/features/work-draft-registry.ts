type Realm = { organizationId: string | undefined; generation: number };
type HeldDraft = { clearFiles(): void };

export function createWorkDraftRegistry<Draft extends HeldDraft>(activeRealm: () => Realm) {
	const entries = new Map<string | null, { draft: Draft }>();
	let realm: Realm | undefined;

	function clear() {
		for (const { draft } of entries.values()) draft.clearFiles();
		entries.clear();
	}

	function sync(next = activeRealm()) {
		if (realm?.organizationId !== next.organizationId || realm?.generation !== next.generation)
			clear();
		realm = next;
		return next;
	}

	function get(organizationId: string, key: string | null) {
		return sync().organizationId === organizationId ? entries.get(key)?.draft : undefined;
	}

	function hold(organizationId: string, key: string | null, draft: Draft) {
		const current = sync();
		if (current.organizationId !== organizationId) return;
		const existing = entries.get(key);
		if (existing && existing.draft !== draft) return;
		const entry = { draft };
		entries.set(key, entry);
		const owns = () => sync().organizationId === organizationId && entries.get(key) === entry;
		return {
			owns,
			release() {
				if (owns()) entries.delete(key);
			}
		};
	}

	function release(organizationId: string, key: string | null, draft: Draft) {
		if (get(organizationId, key) === draft) entries.delete(key);
	}

	function contains(draft: Draft) {
		sync();
		return [...entries.values()].some((entry) => entry.draft === draft);
	}

	return { clear, sync, get, hold, release, contains };
}
