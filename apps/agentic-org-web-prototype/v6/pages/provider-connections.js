import { OFFICES, officeName } from "../data.js";
import {
  ADAPTERS, bindDemoConnection, connectionModels, connectionStatus,
  connectionType, connections, findConnection, isCompatible, modelName, normalizeEndpoint, runtimes, saveApiConnection, saveFoundryConnection,
} from "../model-setup-data.js";
import { esc, hdr, pill, plural, toast } from "../ui.js";
import { checkFoundryFields, foundryFields, mountFoundryRows, readFoundryDeployments } from "./foundry-deployments.js";
import { connectionPath, runtimePath, setupLink } from "./model-setup-ui.js";
import { mountProviderWizard, providerWizard } from "./provider-wizard.js";

export const connectionsTitle = "Agent provider connections";

function connectionList() {
  return `<p class="desc model-setup-intro">Set up subscriptions and API keys here, then reuse them in compatible agent runtimes.</p>
    <ul class="rows model-setup-list" role="list">${connections().map((connection) => {
      const ready = Object.keys(OFFICES).filter((office) => connectionStatus(connection, office) === "Ready").length;
      return `<li><div class="grow"><p class="rt">${setupLink(connectionPath + "/" + connection.id, connection.name, "model-setup-name")}</p>
        <p class="meta">${esc(connectionType(connection))}${connection.endpoint ? " · " + esc(connection.endpoint) : ""}</p></div>
        ${pill(ready ? plural(ready, "office ready", "offices ready") : "Needs setup", ready ? "green" : "amber")}</li>`;
    }).join("")}</ul>`;
}

function connectionForm(connection) {
  const endpointFields = connection.provider === "foundry" ? foundryFields(connection) :
    `<div><label for="connection-endpoint">Base URL</label><input class="field" id="connection-endpoint" name="endpoint" type="url" value="${esc(connection.endpoint)}" required></div>`;
  return `<form class="form model-setup-form" data-model-setup="connection" data-connection="${esc(connection.id)}">
    <div><label for="connection-name">Connection name</label><input class="field" id="connection-name" name="name" maxlength="80" value="${esc(connection.name)}" required></div>
    ${endpointFields}
    <p class="help">Changes to the endpoint or deployments require verification again in each office.</p>
    <div class="model-setup-error" role="alert"></div>
    <div><button class="btn primary" type="submit">Save API connection</button></div>
  </form>`;
}

function officeAvailability(connection) {
  const api = connection.mode === "api";
  const action = api ? "Simulate verification" : "Simulate sign-in";
  const instruction = api ? "Simulate verification in each office that uses this endpoint." :
    "Simulate subscription sign-in for each office that uses this connection.";
  const models = connectionModels(connection).map((id) => esc(modelName(id))).join(", ");
  return `<section class="section model-setup-detail" aria-labelledby="connection-offices">
    <h2 id="connection-offices">Office availability</h2>
    <p class="desc">${instruction}</p>
    <div class="model-setup-error" id="connection-bind-error" role="alert"></div>
    <ul class="rows model-setup-list" role="list">${Object.entries(OFFICES).map(([id, office]) => {
      const status = connectionStatus(connection, id);
      const discovery = connection.detectedAt?.includes(id) ? " · Imported CLI sign-in" : "";
      return `<li><div class="grow" tabindex="-1" data-office-status="${id}"><p class="rt">${esc(office.name)}</p>
        <p class="meta">${esc(status)}${discovery}${status === "Ready" ? " · " + models : ""}</p></div>
        ${status.startsWith("Needs") ? `<form data-model-setup="binding" data-connection="${esc(connection.id)}" data-office="${id}">
          <button class="btn outline" type="submit" aria-label="${action} for ${esc(office.name)}">${action}</button></form>` : ""}
      </li>`;
    }).join("")}</ul>
  </section>`;
}

function connectionDetail(connection) {
  const usedBy = runtimes().filter((runtime) => runtime.connectionIds.includes(connection.id));
  const compatible = Object.entries(ADAPTERS).filter(([id]) => isCompatible(id, connection));
  const usage = usedBy.map((runtime) => setupLink(runtimePath + "/" + runtime.id, runtime.name)).join(", ");
  const details = `<section class="section model-setup-detail" aria-labelledby="connection-summary">
    <h2 id="connection-summary">Connection details</h2>
    <dl class="dl"><dt>Authentication</dt><dd>${esc(connectionType(connection))}</dd>
      ${connection.adapter ? `<dt>CLI</dt><dd>${esc(ADAPTERS[connection.adapter].name)}</dd>` : ""}
      <dt>Compatible runtimes</dt><dd>${compatible.map(([, adapter]) => esc(adapter.name)).join(", ") || "None verified"}</dd>
      <dt>Used by</dt><dd>${usage || "No agent runtimes yet"}</dd></dl>
  </section>`;
  return details + (connection.mode === "api" ? connectionForm(connection) : "") + officeAvailability(connection);
}

export function providerConnectionsPage(id, tabs) {
  if (!id) {
    const actions = setupLink(runtimePath + "/discover", "Discover runtimes", "btn outline") +
      setupLink(connectionPath + "/new", "New connection", "btn primary");
    return { header: hdr(connectionsTitle, "", actions), body: tabs + connectionList(), trail: [[null, connectionsTitle]] };
  }
  const item = findConnection(id);
  const name = id === "new" ? "New agent provider connection" : item?.name;
  if (!name) return null;
  return {
    header: hdr(name, ""),
    body: item ? connectionDetail(item) : providerWizard(),
    trail: [[connectionPath, connectionsTitle], [null, name]],
  };
}

function updateFoundry(form, current, name, resource, error) {
  const deployments = readFoundryDeployments(form);
  const endpoint = checkFoundryFields(resource, deployments, error);
  if (!endpoint) return false;
  return !!saveFoundryConnection(current.id, { name, endpoint, deployments, authentication: current.authentication });
}

function submitConnection(form, error, rerender) {
  const current = findConnection(form.dataset.connection);
  const values = new FormData(form);
  const name = values.get("name").trim();
  if (!name) { error.textContent = "Enter a name for this connection."; return; }
  const resource = values.get("endpoint").trim();
  const updated = current.provider === "foundry" ? updateFoundry(form, current, name, resource, error) :
    saveApiConnection(current.id, { name, endpoint: normalizeEndpoint(resource), protocol: current.protocol });
  if (!updated) {
    error.textContent ||= "Enter an HTTP or HTTPS base URL without embedded credentials or a fragment.";
    form.elements.endpoint.focus();
    return;
  }
  rerender();
  document.querySelector("#connection-endpoint, #foundry-resource")?.focus();
  toast("API connection saved.", "check-circle");
}

export function mountProviderConnections(main, rerender) {
  mountProviderWizard(main);
  for (const form of main.querySelectorAll('form[data-model-setup="connection"]')) {
    const deployments = form.querySelector(".foundry-deployments");
    if (deployments) mountFoundryRows(deployments);
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      const error = form.querySelector('[role="alert"]');
      error.textContent = "";
      try {
        submitConnection(form, error, rerender);
      } catch {
        error.textContent = "Couldn’t save this connection in the browser. Try again.";
      }
    });
  }
  for (const form of main.querySelectorAll('form[data-model-setup="binding"]')) {
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      const { connection, office } = form.dataset;
      try {
        if (!bindDemoConnection(connection, office)) return;
      } catch {
        main.querySelector("#connection-bind-error").textContent = "Couldn’t save office availability in the browser. Try again.";
        return;
      }
      rerender();
      main.querySelector(`[data-office-status="${CSS.escape(office)}"]`)?.focus();
      toast(`Demo connection ready at ${officeName(office)}.`, "check-circle");
    });
  }
}
