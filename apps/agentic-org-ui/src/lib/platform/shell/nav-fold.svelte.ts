import { afterNavigate } from '$app/navigation';
import { page } from '$app/state';

/**
 * Fold state of a foldable sidebar section. Being on one of its pages (landing or in-app
 * navigation) opens it for the visit only: nothing is saved until the person toggles it, a toggle
 * decides from what is shown and wins only while the person stays on that pathname (query-only
 * navigation keeps it), and leaving the section returns to the saved preference. Must be created
 * while a component initialises.
 */
export function navFold(open: () => boolean, onToggleOpen: () => void, onSection: () => boolean) {
	let toggledAt = $state<string | null>(null);
	// Leaving and returning to the same pathname is a new visit, so a stale toggle must not win.
	afterNavigate(({ to }) => {
		if (to?.url.pathname !== toggledAt) toggledAt = null;
	});
	function shown() {
		return onSection() && toggledAt !== page.url.pathname ? true : open();
	}
	return {
		get shown() {
			return shown();
		},
		toggle() {
			const wanted = !shown();
			toggledAt = page.url.pathname;
			if (wanted !== open()) onToggleOpen();
		}
	};
}
