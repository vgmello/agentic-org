import { OFFICES, officeName } from "../data.js";
import {
  ADAPTERS, PROVIDER_OPTIONS, PROTOCOLS, connectionModels, findSubscription, isCompatible, modelName,
  normalizeEndpoint, registerSubscription, saveApiConnection,
} from "../model-setup-data.js";
import { esc, toast } from "../ui.js";
import { connectionPath, option, setupLink } from "./model-setup-ui.js";

const steps = ["Provider", "Authenticate", "Review"];
export function providerWizard() {
  return '<div class="provider-wizard" data-provider-wizard></div>';
}

function stageIndicator(stage) {
  return `<ol class="provider-steps" aria-label="Connection setup progress">${steps.map((name, index) =>
    `<li${index === stage ? ' aria-current="step"' : ""}>${name}</li>`).join("")}</ol>`;
}

function chooseProvider(draft) {
  return `<div class="provider-options" role="group" aria-label="Providers">${Object.entries(PROVIDER_OPTIONS).map(([provider, item]) => {
    const methods = item.cli.length ? "CLI subscription · API key" : provider === "foundry" ? "API key · Microsoft Entra ID" : "API key";
    return `<label class="provider-option"><input type="radio" name="provider" value="${provider}"${draft.provider === provider ? " checked" : ""} required>
      <span><strong>${esc(item.name)}</strong><span class="help">${methods}</span></span></label>`;
  }).join("")}</div>`;
}

function endpointDefault(provider, protocol) {
  if (provider === "kimi") return protocol === "anthropic" ? "https://api.kimi.ai/coding/" : "https://api.kimi.ai/coding/v1";
  if (provider === "foundry") return "";
  return PROTOCOLS[protocol].example;
}

function subscriptionFields(provider, draft) {
  return `<div><label for="wizard-cli">Sign in with</label><select class="field" id="wizard-cli" name="adapter" required>
    ${provider.cli.map((value) => option(value, ADAPTERS[value].name, draft.adapter)).join("")}</select></div>
    <div><label for="wizard-account">Demo subscription account</label><input class="field" id="wizard-account" name="subscription" value="${esc(draft.subscription || "")}" placeholder="e.g. Engineering account" maxlength="100" required>
      <p class="help">In production, sign-in verifies the subscription identity. Use distinct demo accounts to try multiple subscriptions.</p></div>`;
}

function apiFields(provider, draft) {
  const protocol = draft.protocol || provider.protocols[0];
  const initialEndpoint = draft.endpoint ?? endpointDefault(draft.provider, protocol);
  const foundry = draft.provider === "foundry" ? `<div><label for="wizard-model">Deployed model</label><select class="field" id="wizard-model" name="modelId" required>
    ${option("", "Choose a model")}${Object.entries(provider.models).map(([id, name]) => option(id, name, draft.modelId)).join("")}</select></div>
    <div><label for="wizard-deployment">Deployment name</label><input class="field" id="wizard-deployment" name="deployment" value="${esc(draft.deployment || "")}" placeholder="e.g. opus-production" required maxlength="120"></div>` : "";
  const credentials = draft.method === "entra" ? '<p class="help">Use a demo Entra identity for the selected office.</p>' :
    '<div><label for="wizard-key">Demo API key</label><input class="field" id="wizard-key" type="password" autocomplete="off" placeholder="Enter a dummy key" required><p class="help">Use a dummy value. Keys are never saved in the prototype.</p></div>';
  return `<div><label for="wizard-contract">API contract</label><select class="field" id="wizard-contract" name="protocol" required>
    ${provider.protocols.map((value) => option(value, PROTOCOLS[value].name, protocol)).join("")}</select></div>
    <div><label for="wizard-endpoint">Base URL</label><input class="field" id="wizard-endpoint" name="endpoint" type="url" value="${esc(initialEndpoint)}" placeholder="https://your-endpoint.example/anthropic" required></div>
    ${foundry}${credentials}`;
}

function authenticationFields(draft) {
  const provider = PROVIDER_OPTIONS[draft.provider];
  const methods = [...(provider.cli.length ? [["subscription", "CLI subscription"]] : []), ["api", "API key"]];
  if (draft.provider === "foundry") methods.push(["entra", "Microsoft Entra ID"]);
  return `<div><label for="wizard-method">Authentication</label><select class="field" id="wizard-method" name="method">
    ${methods.map(([value, name]) => option(value, name, draft.method)).join("")}</select></div>
    <div><label for="wizard-name">Connection name</label><input class="field" id="wizard-name" name="name" value="${esc(draft.name || "")}" placeholder="e.g. ${esc(provider.name)} work" maxlength="80" required></div>
    <div><label for="wizard-office">Office</label><select class="field" id="wizard-office" name="office">
    ${Object.entries(OFFICES).map(([id, office]) => option(id, office.name, draft.office || "hq")).join("")}</select></div>
    ${draft.method === "subscription" ? subscriptionFields(provider, draft) : apiFields(provider, draft)}`;
}

function proposedConnection(draft) {
  return { ...draft, mode: draft.method === "subscription" ? "subscription" : "api" };
}

function reviewConnection(draft) {
  const connection = proposedConnection(draft);
  const auth = draft.method === "subscription" ? ADAPTERS[draft.adapter].name + " CLI sign-in" :
    draft.method === "entra" ? "Microsoft Entra ID" : "API key";
  const compat = Object.entries(ADAPTERS).filter(([id]) => isCompatible(id, connection));
  const models = connectionModels(connection);
  return `<dl class="dl provider-review">
    <dt>Connection</dt><dd>${esc(draft.name)}</dd><dt>Authentication</dt><dd>${esc(auth)}</dd><dt>Office</dt><dd>${esc(officeName(draft.office))} · verified in demo</dd>
    ${connection.mode === "api" ? `<dt>Base URL</dt><dd>${esc(draft.endpoint)}</dd><dt>API contract</dt><dd>${esc(PROTOCOLS[draft.protocol].name)}</dd>` : `<dt>Subscription</dt><dd>${esc(draft.subscription)}</dd>`}
    <dt>Compatible runtimes</dt><dd>${compat.map(([, adapter]) => esc(adapter.name)).join(", ") || "None verified"}</dd>
    <dt>Discovered models</dt><dd><ul role="list">${models.map((id) =>
      `<li>${esc(modelName(id))}${draft.deployment ? `<span class="muted"> · ${esc(draft.deployment)}</span>` : ""}</li>`).join("")}</ul></dd>
  </dl>`;
}

function renderWizard(root, draft, stage) {
  const title = ["Choose a provider", "Authenticate " + (PROVIDER_OPTIONS[draft.provider]?.name || ""), "Review connection"][stage];
  const body = [chooseProvider, authenticationFields, reviewConnection][stage](draft);
  const action = ["Continue", draft.method === "subscription" ? "Simulate CLI sign-in" : "Verify demo connection", "Add connection"][stage];
  root.innerHTML = stageIndicator(stage) + `<form class="form model-setup-form" aria-labelledby="provider-stage">
    <h2 id="provider-stage" tabindex="-1">${esc(title)}</h2>${body}
    <div class="model-setup-error" role="alert"></div>
    <div class="model-setup-actions"><button class="btn primary" type="submit">${action}</button>
      ${stage ? '<button class="btn outline" type="button" data-provider-back>Back</button>' : setupLink(connectionPath, "Cancel")}</div>
  </form>`;
}

function verifyDraft(draft, error) {
  if (!draft.name) { error.textContent = "Enter a connection name."; return false; }
  if (OFFICES[draft.office]?.status !== "Online") { error.textContent = "Choose an online office to verify this demo connection."; return false; }
  if (draft.method === "subscription") {
    const existing = findSubscription(draft.adapter, draft.subscription);
    if (existing) error.innerHTML = `This subscription already has a connection. ${setupLink(connectionPath + "/" + existing.id, "Open " + existing.name)}.`;
    return Boolean(draft.subscription && !existing);
  }
  draft.endpoint = normalizeEndpoint(draft.endpoint);
  if (!draft.endpoint) { error.textContent = "Enter an HTTP or HTTPS base URL without embedded credentials or a fragment."; return false; }
  if (draft.provider === "foundry" && !draft.deployment) { error.textContent = "Enter the Foundry deployment name."; return false; }
  return true;
}

function saveVerified(draft) {
  if (draft.method === "subscription") return registerSubscription(draft.adapter, draft.subscription, draft.name, draft.office)?.connection;
  return saveApiConnection("", {
    name: draft.name, provider: draft.provider, protocol: draft.protocol, endpoint: draft.endpoint, office: draft.office,
    authentication: draft.method, modelId: draft.modelId, deployment: draft.deployment,
  });
}

function updateAuthenticationField(target, draft, repaint) {
  if (target.name === "method") {
    const root = target.closest("[data-provider-wizard]");
    Object.assign(draft, Object.fromEntries(new FormData(target.form)));
    repaint(false);
    root.querySelector("#wizard-method").focus();
  }
  if (target.name === "protocol") {
    const endpoint = target.form.elements.endpoint;
    const previous = draft.protocol || PROVIDER_OPTIONS[draft.provider].protocols[0];
    if (!endpoint.value || endpoint.value === endpointDefault(draft.provider, previous)) {
      endpoint.value = endpointDefault(draft.provider, target.value);
    }
    draft.protocol = target.value;
  }
}

function finishWizard(draft, error) {
  try {
    const connection = saveVerified(draft);
    if (!connection) { error.textContent = "Couldn’t save this connection. Review the authentication details."; return; }
    location.hash = connectionPath + "/" + connection.id;
    toast("Provider connection added.", "check-circle");
  } catch {
    error.textContent = "Couldn’t save this connection in the browser. Try again.";
  }
}

function advanceWizard(stage, draft, form, error) {
  if (stage === 2) { finishWizard(draft, error); return null; }
  const data = Object.fromEntries([...new FormData(form)].map(([key, value]) => [key, value.trim()]));
  if (stage === 0) {
    if (draft.provider === data.provider) return draft;
    return { ...data, method: PROVIDER_OPTIONS[data.provider].cli.length ? "subscription" : "api" };
  }
  Object.assign(draft, data);
  return verifyDraft(draft, error) ? draft : null;
}

export function mountProviderWizard(main) {
  const root = main.querySelector("[data-provider-wizard]");
  if (!root) return;
  let stage = 0, draft = {};
  const show = (focus = true) => {
    renderWizard(root, draft, stage);
    if (focus) root.querySelector("#provider-stage").focus();
  };
  show(false);
  root.addEventListener("change", ({ target }) => updateAuthenticationField(target, draft, show));
  root.addEventListener("click", (event) => {
    if (!event.target.closest("[data-provider-back]")) return;
    stage -= 1;
    show();
  });
  root.addEventListener("submit", (event) => {
    event.preventDefault();
    const error = root.querySelector('[role="alert"]');
    error.textContent = "";
    const next = advanceWizard(stage, draft, event.target, error);
    if (!next) return;
    draft = next;
    stage += 1;
    show();
  });
}
