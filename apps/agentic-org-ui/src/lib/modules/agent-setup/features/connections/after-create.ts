/** After the office confirms a new connection: reload the list (the header's Add button stays mounted, so focus returns to it). */
export function afterCreate(controller: { reload(): unknown }): void {
	void controller.reload();
}
