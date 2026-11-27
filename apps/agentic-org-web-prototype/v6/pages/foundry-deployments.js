import { PROVIDER_OPTIONS, PROTOCOLS, foundryBaseUrl, foundryDeployments, normalizeFoundryResource, validFoundryDeployments } from "../model-setup-data.js";
import { esc } from "../ui.js";
import { option } from "./model-setup-ui.js";

function deploymentRow(deployment = {}) {
  return `<fieldset data-foundry-row class="foundry-deployment">
    <legend></legend>
    <label>Deployment name<input class="field" data-field="name" value="${esc(deployment.name || "")}"
      placeholder="e.g. opus-production" maxlength="120" required></label>
    <label>API contract<select class="field" data-field="protocol">
      ${PROVIDER_OPTIONS.foundry.protocols.map((id) => option(id, PROTOCOLS[id].name, deployment.protocol)).join("")}</select></label>
    <label>Underlying model ID <span class="muted">(optional)</span>
      <input class="field" data-field="model" value="${esc(deployment.model || "")}" placeholder="e.g. claude-opus" maxlength="120"></label>
    <button class="btn outline" type="button" data-foundry-remove>Remove</button>
  </fieldset>`;
}

export function foundryFields(connection) {
  const deployments = foundryDeployments(connection);
  return `<div><label for="foundry-resource">Foundry resource URL</label>
    <input class="field" id="foundry-resource" name="endpoint" type="url" value="${esc(connection.endpoint || "")}"
      placeholder="https://your-resource.services.ai.azure.com" required></div>
    <div class="foundry-deployments">
      <h3>Deployments</h3>
      <p class="help">Enter names from your Foundry resource. The API receives the deployment name. The optional model ID identifies the underlying model when the name is an alias.</p>
      <div data-foundry-rows>${deployments.length ? deployments.map(deploymentRow).join("") : deploymentRow()}</div>
      <button class="btn outline" type="button" data-foundry-add>Add deployment</button>
    </div>`;
}

export function readFoundryDeployments(form) {
  return [...form.querySelectorAll("[data-foundry-row]")].map((row) => {
    const read = (field) => row.querySelector(`[data-field="${field}"]`).value.trim();
    return { name: read("name"), protocol: read("protocol"), model: read("model") };
  });
}

export function checkFoundryFields(resource, deployments, error) {
  const url = normalizeFoundryResource(resource);
  if (!url) { error.textContent = "Enter a valid HTTPS Foundry resource URL."; return null; }
  if (!validFoundryDeployments(deployments)) {
    error.textContent = "Enter at least one deployment, with a unique name for each API contract.";
    return null;
  }
  return url;
}

export function mountFoundryRows(container) {
  function updateRows() {
    const rows = [...container.querySelectorAll("[data-foundry-row]")];
    rows.forEach((row, index) => {
      row.querySelector("legend").textContent = `Deployment ${index + 1}`;
      const button = row.querySelector("[data-foundry-remove]");
      button.setAttribute("aria-label", `Remove deployment ${index + 1}`);
      button.disabled = rows.length === 1;
    });
  }
  updateRows();
  container.addEventListener("click", (event) => {
    if (event.target.closest("[data-foundry-add]")) {
      const rows = container.querySelector("[data-foundry-rows]");
      rows.insertAdjacentHTML("beforeend", deploymentRow());
      updateRows();
      rows.lastElementChild.querySelector("input").focus();
    }
    const remove = event.target.closest("[data-foundry-remove]");
    if (remove && !remove.disabled) {
      remove.closest("[data-foundry-row]").remove();
      updateRows();
      container.querySelector("[data-foundry-add]").focus();
    }
  });
}

export function foundryDeploymentList(connection) {
  return `<ul class="foundry-deployment-list" role="list">${foundryDeployments(connection).map((deployment) => {
    const endpoint = foundryBaseUrl(connection.endpoint, deployment.protocol);
    return `<li><strong>${esc(deployment.name)}</strong>
      <span>${esc(PROTOCOLS[deployment.protocol].name)}${deployment.model ? " · " + esc(deployment.model) : ""}</span>
      ${endpoint ? `<span>${esc(endpoint)}</span>` : ""}</li>`;
  }).join("")}</ul>`;
}
