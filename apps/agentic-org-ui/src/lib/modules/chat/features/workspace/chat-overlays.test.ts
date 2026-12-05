import { describe, expect, it, vi } from 'vitest';
import type { ChatView } from '$lib/modules/messaging';
import type { ChatPanelKind } from '../../types';
import { ChatOverlayController } from './chat-overlays.svelte';

function makeController(opts?: {
	view?: ChatView;
	searching?: boolean;
	detailsToggleVisible?: boolean;
	searchMounted?: boolean;
}) {
	const dismissOpenDialogs = vi.fn();
	const onWritePlace = vi.fn();
	const focusFind = vi.fn();
	const focusSearch = vi.fn();
	const detailsToggleVisible = opts?.detailsToggleVisible ?? true;
	const searchMounted = opts?.searchMounted ?? true;
	const detailsToggle = {
		focus: vi.fn(),
		isConnected: true,
		getClientRects: () => (detailsToggleVisible ? [{ width: 80, height: 32 }] : [])
	} as unknown as HTMLButtonElement;
	const heading = {
		focus: vi.fn(),
		isConnected: true,
		getClientRects: () => [{ width: 120, height: 24 }],
		closest: () => null,
		tabIndex: -1,
		hasAttribute: () => true,
		getAttribute: () => '-1'
	} as unknown as HTMLHeadingElement;
	const ctrl: ChatOverlayController = new ChatOverlayController({
		getCompactPanels: () => false,
		getPanelKind: (): ChatPanelKind | undefined =>
			ctrl.showMembers ? 'members' : ctrl.showFiles ? 'files' : ctrl.showPins ? 'pins' : undefined,
		getOfficeRunning: () => true,
		getView: () => opts?.view ?? { type: 'conversation', id: 'c-general' },
		getSearching: () => opts?.searching ?? false,
		getConversationEl: () =>
			({
				querySelector: (selector: string) =>
					selector === '[data-testid="chat-search"]' && (searchMounted || ctrl.searchOpen)
						? { focus: focusSearch }
						: null
			}) as unknown as HTMLElement,
		getListEl: () => undefined,
		getHeading: () => heading,
		getSidebarToggle: () => null,
		getDetailsToggle: () => detailsToggle,
		getPanel: () => undefined,
		getDialogs: () => ({ dismissOpenDialogs }),
		getNavigation: () => ({ focusSelected: vi.fn(), focusFind }),
		onWritePlace,
		onSelectConversation: vi.fn(),
		onResetSearchForThread: vi.fn()
	});
	return { ctrl, dismissOpenDialogs, onWritePlace, detailsToggle, heading, focusFind, focusSearch };
}

describe('ChatOverlayController', () => {
	it('separates modal overlays from Members/Pins/Files/Details for Escape vs browser Back', () => {
		const { ctrl } = makeController();
		ctrl.showMembers = true;
		expect(ctrl.hasModalOverlay()).toBe(false);
		expect(ctrl.hasOpenOverlay()).toBe(true);

		// Escape closes Members panel when no modal dialog is open.
		const preventDefault = vi.fn();
		ctrl.handleWindowKeydown({
			key: 'Escape',
			defaultPrevented: false,
			isComposing: false,
			target: null,
			preventDefault
		} as unknown as KeyboardEvent);
		expect(preventDefault).toHaveBeenCalledOnce();
		expect(ctrl.showMembers).toBe(false);

		// Opening Files closes Members/Pins cleanly, openFiles keeps it open idempotently, and Escape closes Files.
		const opener = { isConnected: false } as HTMLElement;
		ctrl.togglePins(opener);
		ctrl.toggleFiles(opener);
		expect(ctrl.showFiles).toBe(true);
		expect(ctrl.showPins).toBe(false);
		ctrl.openFiles(opener);
		expect(ctrl.showFiles).toBe(true);

		const preventFiles = vi.fn();
		ctrl.handleWindowKeydown({
			key: 'Escape',
			defaultPrevented: false,
			isComposing: false,
			target: null,
			preventDefault: preventFiles
		} as unknown as KeyboardEvent);
		expect(preventFiles).toHaveBeenCalledOnce();
		expect(ctrl.showFiles).toBe(false);

		// Escape closes Details drawer when no side panel is open.
		ctrl.toggleDetails();
		expect(ctrl.showDetails).toBe(true);
		expect(ctrl.hasOpenOverlay()).toBe(true);

		const preventDetails = vi.fn();
		ctrl.handleWindowKeydown({
			key: 'Escape',
			defaultPrevented: false,
			isComposing: false,
			target: null,
			preventDefault: preventDetails
		} as unknown as KeyboardEvent);
		expect(preventDetails).toHaveBeenCalledOnce();
		expect(ctrl.showDetails).toBe(false);

		// Browser Back (dismissAllOverlays) closes Details and Pins cleanly.
		ctrl.showDetails = true;
		ctrl.dismissAllOverlays();
		expect(ctrl.showDetails).toBe(false);

		ctrl.showPins = true;
		ctrl.dismissAllOverlays();
		expect(ctrl.showPins).toBe(false);
		ctrl.dispose();
	});

	it('resets Files, Details, and searchOpen state on view change', () => {
		const { ctrl } = makeController();
		ctrl.showFiles = true;
		ctrl.showDetails = true;
		ctrl.searchOpen = true;
		ctrl.resetForViewChange();
		expect(ctrl.showFiles).toBe(false);
		expect(ctrl.showDetails).toBe(false);
		expect(ctrl.searchOpen).toBe(false);
		ctrl.dispose();
	});

	it('falls back to heading when Details closes after detailsToggle becomes hidden (>=1000px)', async () => {
		const hidden = makeController({ detailsToggleVisible: false });
		hidden.ctrl.showDetails = true;
		hidden.ctrl.closeDetails();
		await Promise.resolve();
		expect(hidden.detailsToggle.focus).not.toHaveBeenCalled();
		expect(hidden.heading.focus).toHaveBeenCalledOnce();
		hidden.ctrl.dispose();

		const visible = makeController({ detailsToggleVisible: true });
		visible.ctrl.showDetails = true;
		visible.ctrl.closeDetails();
		await Promise.resolve();
		expect(visible.detailsToggle.focus).toHaveBeenCalledOnce();
		expect(visible.heading.focus).not.toHaveBeenCalled();
		visible.ctrl.dispose();
	});

	it('opens collapsed conversation search on / and focuses chat-search after tick', async () => {
		const collapsed = makeController({
			view: { type: 'conversation', id: 'c-general' },
			searchMounted: false
		});
		const preventCollapsed = vi.fn();
		collapsed.ctrl.handleWindowKeydown({
			key: '/',
			defaultPrevented: false,
			isComposing: false,
			shiftKey: false,
			metaKey: false,
			ctrlKey: false,
			altKey: false,
			repeat: false,
			target: null,
			preventDefault: preventCollapsed
		} as unknown as KeyboardEvent);
		expect(preventCollapsed).toHaveBeenCalledOnce();
		expect(collapsed.ctrl.searchOpen).toBe(true);
		await Promise.resolve();
		expect(collapsed.focusSearch).toHaveBeenCalledOnce();
		collapsed.ctrl.dispose();
	});

	it('focuses conversation search on / in channels/DMs and rail Find on / in Threads/Mentions', () => {
		const conv = makeController({ view: { type: 'conversation', id: 'c-general' } });
		const preventConv = vi.fn();
		conv.ctrl.handleWindowKeydown({
			key: '/',
			defaultPrevented: false,
			isComposing: false,
			shiftKey: false,
			metaKey: false,
			ctrlKey: false,
			altKey: false,
			repeat: false,
			target: null,
			preventDefault: preventConv
		} as unknown as KeyboardEvent);
		expect(preventConv).toHaveBeenCalledOnce();
		expect(conv.focusSearch).toHaveBeenCalledOnce();
		expect(conv.focusFind).not.toHaveBeenCalled();

		const threads = makeController({ view: { type: 'threads' } });
		const preventThreads = vi.fn();
		threads.ctrl.handleWindowKeydown({
			key: '/',
			defaultPrevented: false,
			isComposing: false,
			shiftKey: false,
			metaKey: false,
			ctrlKey: false,
			altKey: false,
			repeat: false,
			target: null,
			preventDefault: preventThreads
		} as unknown as KeyboardEvent);
		expect(preventThreads).toHaveBeenCalledOnce();
		expect(threads.focusFind).toHaveBeenCalledOnce();
		expect(threads.focusSearch).not.toHaveBeenCalled();

		// Never hijacks editable targets or open modal overlays.
		conv.focusSearch.mockClear();
		conv.ctrl.channelOpen = true;
		const preventModal = vi.fn();
		conv.ctrl.handleWindowKeydown({
			key: '/',
			defaultPrevented: false,
			isComposing: false,
			shiftKey: false,
			metaKey: false,
			ctrlKey: false,
			altKey: false,
			repeat: false,
			target: null,
			preventDefault: preventModal
		} as unknown as KeyboardEvent);
		expect(preventModal).not.toHaveBeenCalled();
		expect(conv.focusSearch).not.toHaveBeenCalled();

		// Never hijacks contenteditable / editable targets.
		conv.ctrl.channelOpen = false;
		class FakeEl {
			isContentEditable = true;
		}
		vi.stubGlobal('HTMLElement', FakeEl);
		try {
			const preventEditable = vi.fn();
			conv.ctrl.handleWindowKeydown({
				key: '/',
				defaultPrevented: false,
				isComposing: false,
				shiftKey: false,
				metaKey: false,
				ctrlKey: false,
				altKey: false,
				repeat: false,
				target: new FakeEl(),
				preventDefault: preventEditable
			} as unknown as KeyboardEvent);
			expect(preventEditable).not.toHaveBeenCalled();
			expect(conv.focusSearch).not.toHaveBeenCalled();
		} finally {
			vi.unstubAllGlobals();
		}
		conv.ctrl.dispose();
		threads.ctrl.dispose();
	});
});
