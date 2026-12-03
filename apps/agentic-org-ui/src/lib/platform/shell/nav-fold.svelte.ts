/**
 * Fold state of a foldable sidebar section. Being on one of its pages (landing or in-app
 * navigation) opens it for the visit only: nothing is saved until the person toggles it, a toggle
 * decides from what is shown and wins until they leave the section, and leaving returns to the
 * saved preference.
 */
export function navFold(open: () => boolean, onToggleOpen: () => void, onSection: () => boolean) {
	let toggled = $state(false);
	// Plain flag, not state: set when the section's pages were left after the last toggle.
	let leftSinceToggle = false;
	function shown() {
		if (!onSection()) {
			leftSinceToggle = true;
			return open();
		}
		return toggled && !leftSinceToggle ? open() : true;
	}
	return {
		get shown() {
			return shown();
		},
		toggle() {
			const wanted = !shown();
			toggled = true;
			leftSinceToggle = false;
			if (wanted !== open()) onToggleOpen();
		}
	};
}
