import { describe, expect, it, vi } from 'vitest';
import { readTranscript } from './http-transcript';

describe('session transcript gateway', () => {
	const result = {
		employee_id: 'a/1',
		session_id: 'r/1',
		format: 'claude',
		truncated: true,
		next_cursor: 5,
		is_live: false,
		file_size_bytes: 120,
		total_entries: 8,
		files: [{ path: '<other>', operations: ['read'], count: 1, last_turn_index: 1 }],
		usage: { input_tokens: 5, output_tokens: 7 },
		entries: [
			{ id: '1', turn_index: 0, kind: 'user_message', text: '<hello>' },
			{
				id: '2',
				turn_index: 0,
				kind: 'tool_call',
				tool_name: 'Read',
				tool_input: { path: '<file>' }
			},
			{ id: '3', turn_index: 0, kind: 'tool_result', is_error: true, tool_output: '<error>' },
			{
				id: '4',
				turn_index: 1,
				kind: 'file_event',
				file_path: '<file>',
				file_action: 'edit',
				diff_preview: '+<insert>'
			},
			{
				id: '5',
				turn_index: 1,
				kind: 'subagent_run',
				subagent: {
					agent_id: 'child',
					format: 'claude',
					entry_count: 1,
					label: 'Child',
					entries: [{ id: '1', turn_index: 0, kind: 'assistant_message', text: '<child>' }]
				}
			}
		]
	};
	const transport = (status: number, body: unknown) => ({
		read: vi.fn().mockResolvedValue({ status, body }),
		submit: vi.fn()
	});

	it('maps the server-redacted transcript, nested entries and truncation', async () => {
		const http = transport(200, { result });
		const signal = new AbortController().signal;
		const log = await readTranscript(http, 'o/1', 'a/1', 'r/1', signal);
		expect(log).toMatchObject({ truncated: true, nextCursor: 5 });
		expect(http.read).toHaveBeenCalledWith(
			'/api/v1/organizations/o%2F1/agents/a%2F1/sessions/r%2F1/transcript',
			signal
		);
		expect(log.entries).toMatchObject([
			{ kind: 'message', text: '<hello>' },
			{ kind: 'tool_call', tool: 'Read' },
			{ kind: 'tool_result', ok: false, output: '<error>' },
			{ kind: 'file', path: '<file>', action: 'edit', diff: [{ op: 'add', text: '<insert>' }] },
			{ kind: 'notice', text: 'Subagent: Child' },
			{ kind: 'message', text: '<child>' },
			{ kind: 'file', path: '<other>', action: 'read' },
			{ kind: 'usage', inputTokens: 5, outputTokens: 7, complete: false },
			{ kind: 'notice' }
		]);
	});

	it('rejects malformed and forbidden responses instead of displaying partial entries', async () => {
		const malformed = transport(200, { result: { ...result, entries: [null] } });
		await expect(readTranscript(malformed, 'o', 'a/1', 'r/1')).rejects.toMatchObject({
			code: 'unavailable'
		});
		await expect(
			readTranscript(transport(403, { result }), 'o', 'a/1', 'r/1')
		).rejects.toMatchObject({ code: 'not_authorized' });
	});
});
