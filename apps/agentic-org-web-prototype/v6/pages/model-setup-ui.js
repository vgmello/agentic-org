import { esc } from "../ui.js";

export const setupPath = "#/settings/agents";
export const connectionPath = setupPath + "/connections";
export const runtimePath = setupPath + "/runtimes";

export function option(value, label, selected) {
  return `<option value="${esc(value)}"${value === selected ? " selected" : ""}>${esc(label)}</option>`;
}

export function setupLink(href, name, classes = "link") {
  return `<a class="${classes}" href="${esc(href)}">${esc(name)}</a>`;
}
