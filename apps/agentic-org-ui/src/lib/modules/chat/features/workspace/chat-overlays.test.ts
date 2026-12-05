import { describe, expect, it, vi } from 'vitest';
import type { ChatPanelKind } from '../../types';
import { ChatOverlayController } from './chat-overlays.svelte';

function makeController() {
	const dismissOpenDialogs = vi.fn();
	const onWritePlace = vi.fn();
	const detailsToggle = { focus: vi.fn(), isConnected: true } as unknown as HTMLButtonElement;
	const ctrl: ChatOverlayController = new ChatOverlayController({
		getCompactPanels: () => false,
		getPanelKind: (): ChatPanelKind | undefined =>
			ctrl.showMembers ? 'members' : ctrl.showFiles ? 'files' : ctrl.showPins ? 'pins' : undefined,
		getOfficeRunning: () => true,
		getConversationEl: () => undefined,
		getListEl: () => undefined,
		getHeading: () => undefined,
		getSidebarToggle: () => null,
		getDetailsToggle: () => detailsToggle,
		getPanel: () => undefined,
		getDialogs: () => ({ dismissOpenDialogs }),
		getNavigation: () => undefined,
		onWritePlace,
		onSelectConversation: vi.fn(),
		onResetSearchForThread: vi.fn()
	});
	return { ctrl, dismissOpenDialogs, onWritePlace, detailsToggle };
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

		// Opening Files closes Members/Pins cleanly, and Escape closes Files.
		const opener = { isConnected: false } as HTMLElement;
		ctrl.togglePins(opener);
		ctrl.toggleFiles(opener);
		expect(ctrl.showFiles).toBe(true);
		expect(ctrl.showPins).toBe(false);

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

	it('resets Files and Details state on view change', () => {
		const { ctrl } = makeController();
		ctrl.showFiles = true;
		ctrl.showDetails = true;
		ctrl.resetForViewChange();
		expect(ctrl.showFiles).toBe(false);
		expect(ctrl.showDetails).toBe(false);
		ctrl.dispose();
	});
});
