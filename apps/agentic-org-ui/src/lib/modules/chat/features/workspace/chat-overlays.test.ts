import { describe, expect, it, vi } from 'vitest';
import type { ChatView } from '$lib/modules/messaging';
import type { ChatPanelKind } from '../../types';
import { ChatOverlayController } from './chat-overlays.svelte';

function makeController(opts?: { view?: ChatView; searching?: boolean }) {
	const dismissOpenDialogs = vi.fn();
	const onWritePlace = vi.fn();
	const focusFind = vi.fn();
	const focusSearch = vi.fn();
	const ctrl: ChatOverlayController = new ChatOverlayController({
		getCompactPanels: () => false,
		getPanelKind: (): ChatPanelKind | undefined =>
			ctrl.showMembers ? 'members' : ctrl.showPins ? 'pins' : undefined,
		getOfficeRunning: () => true,
		getView: () => opts?.view ?? { type: 'conversation', id: 'c-general' },
		getSearching: () => opts?.searching ?? false,
		getConversationEl: () =>
			({
				querySelector: (selector: string) =>
					selector === '[data-testid="chat-search"]' ? { focus: focusSearch } : null
			}) as unknown as HTMLElement,
		getListEl: () => undefined,
		getHeading: () => undefined,
		getSidebarToggle: () => null,
		getPanel: () => undefined,
		getDialogs: () => ({ dismissOpenDialogs }),
		getNavigation: () => ({ focusSelected: vi.fn(), focusFind }),
		onWritePlace,
		onSelectConversation: vi.fn(),
		onResetSearchForThread: vi.fn()
	});
	return { ctrl, dismissOpenDialogs, onWritePlace, focusFind, focusSearch };
}

describe('ChatOverlayController', () => {
	it('separates modal overlays from Members/Pins panels for Escape vs browser Back', () => {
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

		// Browser Back (dismissAllOverlays) closes Pins panel cleanly.
		ctrl.showPins = true;
		ctrl.dismissAllOverlays();
		expect(ctrl.showPins).toBe(false);
		ctrl.dispose();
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
