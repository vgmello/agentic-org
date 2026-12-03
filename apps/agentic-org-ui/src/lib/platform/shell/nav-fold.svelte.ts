/**
 * Fold state of a foldable sidebar section. Landing on one of its pages opens it for this visit
 * only: nothing is saved until the person toggles it, and a toggle decides from what is shown.
 */
export function navFold(open: () => boolean, onToggleOpen: () => void, landedOnSection: boolean) {
	let visitOpen = $state(landedOnSection || null);
	return {
		get shown() {
			return visitOpen ?? open();
		},
		toggle() {
			const wanted = !(visitOpen ?? open());
			visitOpen = null;
			if (wanted !== open()) onToggleOpen();
		}
	};
}
