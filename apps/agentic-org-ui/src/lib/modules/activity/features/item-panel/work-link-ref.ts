/** The task key of a `<prefix><key>` link path, or null when the path isn't one (or is malformed) and must navigate normally. */
export function workLinkRef(pathname: string, prefix: string): string | null {
	if (!pathname.startsWith(prefix)) return null;
	let ref: string;
	try {
		ref = decodeURIComponent(pathname.slice(prefix.length));
	} catch {
		return null;
	}
	return !ref || ref.includes('/') ? null : ref;
}
