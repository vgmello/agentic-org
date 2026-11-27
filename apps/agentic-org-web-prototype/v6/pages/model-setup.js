import { M, OFFICES } from "../data.js";
import { ADAPTERS, agentSelection, availableModels, findRuntime, modelName, runtimes, saveAgentSelection } from "../model-setup-data.js";
import { esc, linkTabs, toast } from "../ui.js";
import { agentRuntimesPage, mountAgentRuntimes, runtimesTitle } from "./agent-runtimes.js";
import { connectionPath, option, runtimePath, setupLink, setupPath } from "./model-setup-ui.js";
import { connectionsTitle, mountProviderConnections, providerConnectionsPage } from "./provider-connections.js";

export function agentSetupTabs(active = "") {
  const tabs = [["connections", connectionsTitle], ["runtimes", runtimesTitle], ["", "Agents"]];
  return `<div class="model-setup-tabs">${linkTabs(setupPath, tabs, active, "Agent setup sections")}</div>`;
}

export function modelSetupPage(section, id) {
  if (section === "connections") return providerConnectionsPage(id, agentSetupTabs(section));
  if (section === "profiles" && !findRuntime(id)) id = null;
  return agentRuntimesPage(id, agentSetupTabs("runtimes"));
}

export function mountModelSetup(main, rerender) {
  mountProviderConnections(main, rerender);
  mountAgentRuntimes(main);
}

function modelOptions(runtimeId, office, selected) {
  const models = availableModels(runtimeId, office);
  return option("", "Choose a model", selected || "") +
    (selected && !models.has(selected) ? option(selected, modelName(selected) + " · unavailable", selected) : "") +
    [...models.keys()].map((id) => option(id, modelName(id), selected)).join("");
}

function routeMessage(runtimeId, office, modelId) {
  if (!office) return "Choose an office to see which models are available there.";
  if (!runtimeId) return "Choose an agent runtime to see its available models.";
  if (OFFICES[office]?.status !== "Online") return "This office is offline.";
  const models = availableModels(runtimeId, office);
  if (!models.size) return "Set up a connection from this runtime at the selected office.";
  if (!modelId) return "Choose a model to see which connection will be tried first.";
  const routes = models.get(modelId);
  if (!routes) return "This runtime has no ready connection for the selected model at this office.";
  const [first, ...fallbacks] = routes;
  const { name } = ADAPTERS[findRuntime(runtimeId).adapter];
  return `${name} via ${first.name}${fallbacks.length ? " · Same-model fallback: " + fallbacks.map((item) => item.name).join(", ") : ""}.`;
}

export function agentModelFields(id) {
  if (M[id].builtin) return `<div><p class="lbl">Model</p><p>${esc(M[id].setup.model)}</p></div>`;
  const { runtimeId, modelId } = agentSelection(id);
  const { office } = M[id].setup;
  return `<div><label for="s-runtime">Agent runtime</label><select class="field" id="s-runtime">
    ${option("", "Choose a runtime", runtimeId || "")}${runtimes().map((runtime) => option(runtime.id, runtime.name, runtimeId)).join("")}</select>
    <div class="help model-setup-manage">${setupLink(runtimePath, "Manage agent runtimes")}${setupLink(connectionPath, "Manage provider connections")}</div></div>
    <div><label for="s-model">Model</label><select class="field" id="s-model" aria-describedby="s-model-route">${modelOptions(runtimeId, office, modelId)}</select>
      <p class="help" id="s-model-route" role="status">${esc(routeMessage(runtimeId, office, modelId))}</p>
      <p class="model-setup-error" id="s-model-error" role="alert"></p></div>`;
}

export function updateAgentModelFields(control) {
  if (!["s-runtime", "s-office", "s-model"].includes(control.id)) return;
  const fields = control.closest(".form");
  const runtime = fields?.querySelector("#s-runtime"), model = fields?.querySelector("#s-model");
  if (!runtime || !model) return;
  const office = fields.querySelector("#s-office").value;
  if (control !== model) {
    const selected = availableModels(runtime.value, office).has(model.value) ? model.value : "";
    model.innerHTML = modelOptions(runtime.value, office, selected);
  }
  fields.querySelector("#s-model-error").textContent = "";
  fields.querySelector("#s-model-route").textContent = routeMessage(runtime.value, office, model.value);
}

function readModelSelection(id, office) {
  const runtime = document.getElementById("s-runtime"), model = document.getElementById("s-model");
  const { runtimeId, modelId } = agentSelection(id);
  const sameRoute = office.value === M[id].setup.office && runtime.value === runtimeId && model.value === modelId;
  const ready = availableModels(runtime.value, office.value).has(model.value);
  if (office.value && runtime.value && model.value && (sameRoute || ready)) {
    return { runtimeId: runtime.value, modelId: model.value };
  }
  const field = !office.value ? office : !runtime.value ? runtime : model;
  field.focus();
  document.getElementById("s-model-error").textContent = "Choose an office, runtime, and model with a ready connection.";
  return null;
}

export function saveAgentSetupFields(id) {
  const agent = M[id];
  const how = document.getElementById("s-how").value;
  const office = document.getElementById("s-office");
  if (agent.builtin) {
    agent.setup.how = how;
    if (Object.hasOwn(OFFICES, office.value)) {
      agent.setup.office = office.value;
      delete agent.setup.needs;
    }
    return true;
  }
  const selection = readModelSelection(id, office);
  if (!selection) return false;
  try {
    saveAgentSelection(id, { ...selection, how, office: office.value });
    return true;
  } catch {
    toast("Couldn’t save setup to this browser.");
    return false;
  }
}
