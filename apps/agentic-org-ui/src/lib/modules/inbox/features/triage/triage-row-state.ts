import type { TriageItem } from './triage-types';

export function rowStateOf(item: TriageItem): 'handled' | 'snoozed' | 'urgent' | 'pending' {
	if (item.state === 'handled') return 'handled';
	if (item.state === 'snoozed') return 'snoozed';
	return item.urgent ? 'urgent' : 'pending';
}

export function rowStateLabelOf(item: TriageItem): string {
	const state = rowStateOf(item);
	if (state === 'handled') return 'Handled';
	if (state === 'snoozed') return 'Snoozed';
	if (state === 'urgent') return 'Urgent';
	return item.typeLabel;
}
