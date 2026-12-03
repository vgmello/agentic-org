import { afterNavigate } from '$app/navigation';

/**
 * Fold state of a foldable sidebar section. Being on one of its pages (landing or in-app
 * navigation) opens it for the visit only: nothing is saved until the person toggles it, a toggle
 * decides from what is shown and wins only until the next navigation, and leaving the section
 * returns to the saved preference. Must be created while a component initialises.
 */
export function navFold(open: () => boolean, onToggleOpen: () => void, onSection: () => boolean) {
	let toggled = $state(false);
	afterNavigate(() => {
		toggled = false;
	});
	function shown() {
		return onSection() && !toggled ? true : open();
	}
	return {
		get shown() {
			return shown();
		},
		toggle() {
			const wanted = !shown();
			toggled = true;
			if (wanted !== open()) onToggleOpen();
		}
	};
}
