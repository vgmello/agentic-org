import { M, OFFICES, officeName } from "../data.js";
import {
  ADAPTERS, PROTOCOLS, agentsLosingModel, connectionModels, connectionType, connections, deploymentForModel, discoverOffice,
  findConnection, findRuntime, isCompatible, modelName, modelsForConnections, runtimes, saveRuntime,
} from "../model-setup-data.js";
import { esc, hdr, pill, plural, toast } from "../ui.js";
import { connectionPath, option, runtimePath, setupLink } from "./model-setup-ui.js";

export const runtimesTitle = "Agent runtimes";

function runtimeList() {
  return `<p class="desc model-setup-intro">A runtime pairs a CLI with an ordered list of compatible provider connections. Agents choose a runtime and a target model.</p>
    <ul class="rows model-setup-list" role="list">${runtimes().map((runtime) => `<li><div class="grow">
      <p class="rt">${setupLink(runtimePath + "/" + runtime.id, runtime.name, "model-setup-name")}</p>
      <p class="meta">${esc(ADAPTERS[runtime.adapter].name)} · ${runtime.connectionIds.map((id) => esc(findConnection(id).name)).join(" → ")}</p>
    </div>${runtime.importedFrom ? pill("Built-in", "gray") : pill(plural(runtime.connectionIds.length, "connection", "connections"), "gray")}</li>`).join("")}</ul>`;
}

function runtimeForm(runtime) {
  const runtimeOption = (id) => option(id, ADAPTERS[id].name, runtime?.adapter);
  return `<form class="form model-setup-form" data-model-setup="runtime" data-runtime="${esc(runtime?.id || "")}">
    <div><label for="agent-runtime-name">Runtime name</label><input class="field" id="agent-runtime-name" name="name" maxlength="80" value="${esc(runtime?.name || "")}" required></div>
    <div><label for="agent-runtime-adapter">Runtime type</label><select class="field" id="agent-runtime-adapter" name="adapter" required${runtime ? " disabled" : ""} aria-describedby="runtime-support">
      ${option("", "Choose a runtime type")}
      <optgroup label="First-class runtimes">${["claude", "codex", "agy"].map(runtimeOption).join("")}</optgroup>
      <optgroup label="Other runtimes">${["gemini", "basic"].map(runtimeOption).join("")}<option disabled>ACP (agent adapter required)</option></optgroup></select>
      <p class="help" id="runtime-support"></p></div>
    <div><label for="agent-runtime-description">Description <span class="muted">(optional)</span></label>
      <textarea class="field" id="agent-runtime-description" name="description" rows="2" maxlength="240">${esc(runtime?.description || "")}</textarea></div>
    <fieldset class="model-setup-order" aria-describedby="connection-order-help">
      <legend>Connection priority</legend>
      <p class="help" id="connection-order-help">The runtime tries the list from top to bottom and skips connections that are unavailable or lack the agent’s chosen model.</p>
      <ol data-runtime-order aria-label="Connection priority" role="list"></ol>
      <p class="model-setup-status" data-order-status role="status"></p>
      <div class="model-setup-actions"><select class="field" aria-label="Connection to add" data-runtime-candidate></select>
        <button class="btn outline" type="button" data-runtime-action="add">Add connection</button></div>
      <p class="help model-setup-manage">${setupLink(connectionPath + "/new", "Create a provider connection")}</p>
    </fieldset>
    <section class="runtime-model-preview" aria-labelledby="runtime-model-heading" hidden>
      <h2 id="runtime-model-heading">Models and routes</h2>
      <p class="help">Each model is listed once. The first ready connection serves it, followed by other ready connections for that model.</p>
      <div><label for="runtime-preview-office">Preview office</label><select class="field" id="runtime-preview-office">
        ${Object.entries(OFFICES).map(([id, office]) => option(id, office.name)).join("")}</select></div>
      <div><label for="runtime-preview-skip">Simulate an unavailable connection</label><select class="field" id="runtime-preview-skip"></select></div>
      <ul class="rows model-setup-list" data-runtime-models role="list" aria-live="polite"></ul>
    </section>
    <p class="model-setup-error" data-runtime-impact role="status"></p>
    <div class="model-setup-error" role="alert"></div>
    <div class="model-setup-actions"><button class="btn primary" type="submit">${runtime ? "Save runtime" : "Create runtime"}</button>${setupLink(runtimePath, "Cancel")}</div>
  </form>`;
}

function discoveryForm() {
  return `<form class="form model-setup-form" data-model-setup="discovery">
    <p class="desc">Check an office for installed Claude Code, Codex and Agy CLIs. A signed-in CLI is imported as a built-in runtime with its subscription connection. This preview uses demo office data.</p>
    <div><label for="model-discovery-office">Office</label><select class="field" id="model-discovery-office" name="office">
      ${Object.entries(OFFICES).map(([id, office]) => option(id, office.name)).join("")}</select></div>
    <div class="model-setup-actions"><button class="btn primary" type="submit">Check demo office</button>${setupLink(runtimePath, "Back to agent runtimes")}</div>
    <section aria-live="polite" aria-atomic="true" data-discovery-result></section>
  </form>`;
}

export function agentRuntimesPage(id, tabs) {
  if (!id) {
    const actions = setupLink(runtimePath + "/discover", "Discover runtimes", "btn outline") +
      setupLink(runtimePath + "/new", "New runtime", "btn primary");
    return { header: hdr(runtimesTitle, "", actions), body: tabs + runtimeList(), trail: [[null, runtimesTitle]] };
  }
  const runtime = findRuntime(id);
  const title = id === "new" ? "New agent runtime" : id === "discover" ? "Discover runtimes" : runtime?.name;
  if (!title) return null;
  const subtitle = runtime?.importedFrom ? "Built-in · imported from " + esc(officeName(runtime.importedFrom)) : "";
  return {
    header: hdr(title, subtitle),
    body: id === "discover" ? discoveryForm() : runtimeForm(runtime),
    trail: [[runtimePath, runtimesTitle], [null, title]],
  };
}

function priorityRow(id, index, count, adapter) {
  const connection = findConnection(id);
  const name = connection.name;
  const models = connectionModels(connection, adapter).map((model) => esc(modelName(model))).join(", ");
  const control = (action, label, disabled = false) => `<button class="btn outline" type="button" data-runtime-action="${action}" aria-label="${label} ${esc(name)}"${disabled ? " disabled" : ""}>${label}</button>`;
  return `<li data-connection="${esc(id)}"><span class="model-setup-position" aria-hidden="true">${index + 1}</span>
    <div class="model-setup-priority-item"><p class="model-setup-name">${esc(name)}</p><p class="meta muted">${models}</p></div>
    <div class="model-setup-actions">${control("up", "Move up", index === 0)}${control("down", "Move down", index === count - 1)}${control("remove", "Remove")}</div></li>`;
}

function compatibleText(adapter) {
  if (!adapter) return "Choose a runtime type to see compatible connections.";
  const { name, protocol, command } = ADAPTERS[adapter];
  return command ? `Supports ${name} subscriptions and ${PROTOCOLS[protocol].name} endpoints.` : `Supports ${PROTOCOLS[protocol].name} endpoints.`;
}

function connectionPrompt(adapter, matching, remaining) {
  if (!adapter) return "Choose a runtime type first";
  if (remaining.length) return "Choose a connection";
  return matching.length ? "All compatible connections added" : "No compatible connections";
}

function renderOrder(form, selected) {
  const adapter = form.elements.adapter.value;
  const matching = connections().filter((connection) => isCompatible(adapter, connection));
  const remaining = matching.filter((connection) => !selected.includes(connection.id));
  const placeholder = connectionPrompt(adapter, matching, remaining);
  form.querySelector("[data-runtime-order]").innerHTML = selected.map((id, index) => priorityRow(id, index, selected.length, adapter)).join("");
  const candidate = form.querySelector("[data-runtime-candidate]");
  candidate.innerHTML = option("", placeholder) + remaining.map((item) => option(item.id, item.name + " · " + connectionType(item))).join("");
  candidate.disabled = !remaining.length;
  form.querySelector('[data-runtime-action="add"]').disabled = !remaining.length;
  form.querySelector("#runtime-support").textContent = compatibleText(adapter);
  renderImpact(form, selected);
  updatePreview(form, selected, adapter);
}

function updatePreview(form, selected, adapter) {
  const section = form.querySelector(".runtime-model-preview");
  section.hidden = !selected.length;
  const skip = section.querySelector("#runtime-preview-skip");
  const unavailable = skip.value;
  skip.innerHTML = option("", "None", unavailable) + selected.map((id) => option(id, findConnection(id).name, unavailable)).join("");
  const catalog = modelsForConnections(adapter, selected);
  const office = section.querySelector("#runtime-preview-office").value;
  const routes = modelsForConnections(adapter, selected.filter((id) => id !== skip.value), office);
  section.querySelector("[data-runtime-models]").innerHTML = [...catalog.keys()].map((id) => {
    const names = (routes.get(id) || []).map((connection) => {
      const deployment = deploymentForModel(connection, adapter, id);
      return esc(deployment ? connection.name + " (" + deployment + ")" : connection.name);
    }).join(" → ");
    return `<li><div class="grow"><p class="rt">${esc(modelName(id))}</p><p class="meta">${names || "No ready connection in this office"}</p></div></li>`;
  }).join("");
}

function renderImpact(form, selected) {
  const affected = agentsLosingModel(form.dataset.runtime, selected).map((id) => M[id].name);
  form.querySelector("[data-runtime-impact]").textContent = affected.length
    ? `No ready connection for the current model after saving: ${affected.join(", ")}.`
    : "";
}

function changeOrder(selected, id, action) {
  const index = selected.indexOf(id);
  if (action === "add") selected.push(id);
  else if (action === "remove") selected.splice(index, 1);
  else {
    const target = index + (action === "up" ? -1 : 1);
    [selected[index], selected[target]] = [selected[target], id];
  }
}

function moveFocus(form, id, action) {
  const row = form.querySelector(`[data-connection="${CSS.escape(id)}"]`);
  const next = row?.querySelector(`[data-runtime-action="${action}"]:enabled`) ||
    row?.querySelector("[data-runtime-action]:enabled") || form.querySelector("[data-runtime-candidate]");
  if (next.disabled) form.elements.name.focus();
  else next.focus();
}

function mountRuntimeForm(form) {
  const selected = [...(findRuntime(form.dataset.runtime)?.connectionIds || [])];
  const candidate = form.querySelector("[data-runtime-candidate]");
  const orderStatus = form.querySelector("[data-order-status]");
  const error = form.querySelector('[role="alert"]');
  renderOrder(form, selected);
  form.querySelector(".runtime-model-preview").addEventListener("change", () => updatePreview(form, selected, form.elements.adapter.value));
  form.elements.adapter.addEventListener("change", () => {
    selected.length = 0;
    orderStatus.textContent = "";
    error.textContent = "";
    renderOrder(form, selected);
  });
  form.addEventListener("click", (event) => {
    const button = event.target.closest("[data-runtime-action]");
    if (!button) return;
    const action = button.dataset.runtimeAction;
    const id = button.closest("[data-connection]")?.dataset.connection || candidate.value;
    if (!id) { candidate.focus(); return; }
    changeOrder(selected, id, action);
    renderOrder(form, selected);
    moveFocus(form, id, action);
    const name = findConnection(id).name;
    orderStatus.textContent = action === "remove" ? `${name} removed.` : `${name}, position ${selected.indexOf(id) + 1} of ${selected.length}.`;
    error.textContent = "";
  });
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    try {
      const runtime = saveRuntime(form.dataset.runtime, {
        name: form.elements.name.value.trim(),
        adapter: form.elements.adapter.value,
        description: form.elements.description.value.trim(),
        connectionIds: selected,
      });
      if (!runtime) { error.textContent = "Enter a name and add at least one compatible connection."; return; }
      location.hash = runtimePath;
      toast(`Saved runtime ${runtime.name}.`, "check-circle");
    } catch {
      error.textContent = "Couldn’t save this runtime in the browser. Try again.";
    }
  });
}

function discoveryResult(results, office) {
  if (!results) return `<p>${esc(officeName(office))} is offline. Check again when it connects.</p>`;
  if (!results.length) return `<p>No supported CLI was found at ${esc(officeName(office))}.</p>`;
  return `<h2>${esc(officeName(office))} results</h2><ul class="rows model-setup-list" role="list">${results.map(({ adapter, status, connectionId }) => {
    const { name, command } = ADAPTERS[adapter];
    const runtime = connectionId ? setupLink(runtimePath + "/builtin-" + adapter, name, "model-setup-name") : esc(name);
    const connection = connectionId ? setupLink(connectionPath + "/" + connectionId, findConnection(connectionId).name) : "Installed CLI · " + esc(command);
    return `<li><div class="grow"><p class="rt">${runtime}</p><p class="meta">${connection}</p></div>
      ${pill(status, connectionId ? "green" : "amber")}</li>`;
  }).join("")}</ul>`;
}

function mountDiscovery(form) {
  const output = form.querySelector("[data-discovery-result]");
  form.elements.office.addEventListener("change", () => { output.textContent = ""; });
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const office = form.elements.office.value;
    try {
      output.innerHTML = discoveryResult(discoverOffice(office), office);
    } catch {
      output.textContent = "Couldn’t save discovered runtimes in the browser. Try again.";
    }
  });
}

export function mountAgentRuntimes(main) {
  const runtime = main.querySelector('form[data-model-setup="runtime"]');
  const discovery = main.querySelector('form[data-model-setup="discovery"]');
  if (runtime) mountRuntimeForm(runtime);
  if (discovery) mountDiscovery(discovery);
}
