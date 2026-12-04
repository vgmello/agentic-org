// A second hop with no static imports: the panel's preload list then lives in this chunk, not in Activity's.
export const loadPanel = () => import('./ActivityItemPanel.svelte');
