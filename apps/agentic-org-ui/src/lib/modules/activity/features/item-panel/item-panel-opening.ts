/** How the open panel was reached: `pushed` when the host pushed `?item=` (closing pops it), and the link that did. */
export type ItemPanelOpening = { pushed: boolean; opener: HTMLElement | null };
