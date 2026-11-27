import { OFFICES, officeName } from "../data.js";
import {
  ADAPTERS, PROVIDER_OPTIONS, PROTOCOLS, connectionModels, findSubscription, isCompatible, modelName,
  normalizeEndpoint, registerSubscription, saveApiConnection, saveFoundryConnection, detectedSubscription,
} from "../model-setup-data.js";
import { esc, toast } from "../ui.js";
import { checkFoundryFields, foundryDeploymentList, foundryFields, mountFoundryRows, readFoundryDeployments } from "./foundry-deployments.js";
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
  return PROTOCOLS[protocol].example;
}

function subscriptionFields(provider, draft) {
  return `<div><label for="wizard-cli">Sign in with</label><select class="field" id="wizard-cli" name="adapter" required>
    ${provider.cli.map((value) => option(value, ADAPTERS[value].name, draft.adapter)).join("")}</select></div>
    <div><label for="wizard-sign-in">Account</label><select class="field" id="wizard-sign-in" name="signIn">
      ${option("existing", "Use an existing CLI sign-in", draft.signIn)}${option("another", "Sign in with another account", draft.signIn)}</select>
      <p class="help">The provider identifies the subscription after sign-in. Choose another account to connect a separate subscription.</p>
      <p class="help">This prototype simulates sign-in.</p></div>`;
}

function apiFields(provider, draft) {
  const credentials = draft.method === "entra" ? '<p class="help">The prototype simulates authorization with the selected office’s Azure identity.</p>' :
    '<div><label for="wizard-key">Demo API key</label><input class="field" id="wizard-key" type="password" autocomplete="off" placeholder="Enter a dummy key" required><p class="help">Use a dummy value. Keys are never saved in the prototype.</p></div>';
  if (draft.provider === "foundry") return credentials + foundryFields(draft);
  const protocol = draft.protocol || provider.protocols[0];
  const initialEndpoint = draft.endpoint ?? endpointDefault(draft.provider, protocol);
  return `<div><label for="wizard-contract">API contract</label><select class="field" id="wizard-contract" name="protocol" required>
    ${provider.protocols.map((value) => option(value, PROTOCOLS[value].name, protocol)).join("")}</select></div>
    <div><label for="wizard-endpoint">Base URL</label><input class="field" id="wizard-endpoint" name="endpoint" type="url" value="${esc(initialEndpoint)}" required></div>
    ${credentials}`;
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

function reviewedAccess(draft) {
  if (draft.method === "subscription") {
    const account = draft.signIn === "existing" ? "Existing CLI sign-in" : "Separate account";
    return `<dt>Account</dt><dd>${account}</dd>`;
  }
  if (draft.provider === "foundry") {
    return `<dt>Foundry resource</dt><dd>${esc(draft.endpoint)}</dd><dt>Deployments</dt><dd>${foundryDeploymentList(draft)}</dd>`;
  }
  return `<dt>Base URL</dt><dd>${esc(draft.endpoint)}</dd><dt>API contract</dt><dd>${esc(PROTOCOLS[draft.protocol].name)}</dd>`;
}

function reviewConnection(draft) {
  const connection = proposedConnection(draft);
  const auth = draft.method === "subscription" ? ADAPTERS[draft.adapter].name + " CLI sign-in" :
    draft.method === "entra" ? "Microsoft Entra ID" : "API key";
  const compat = Object.entries(ADAPTERS).filter(([id]) => isCompatible(id, connection));
  const models = draft.provider === "foundry" ? "" : `<dt>Discovered models</dt><dd><ul role="list">${connectionModels(connection).map((id) =>
    `<li>${esc(modelName(id))}</li>`).join("")}</ul></dd>`;
  return `<dl class="dl provider-review">
    <dt>Connection</dt><dd>${esc(draft.name)}</dd><dt>Authentication</dt><dd>${esc(auth)}</dd><dt>Office</dt><dd>${esc(officeName(draft.office))} · verified in demo</dd>
    ${reviewedAccess(draft)}
    <dt>Compatible runtimes</dt><dd>${compat.map(([, adapter]) => esc(adapter.name)).join(", ") || "None verified"}</dd>
    ${models}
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

function verifySubscription(draft, error) {
  if (draft.signIn === "existing") {
    draft.subscription = detectedSubscription(draft.office, draft.adapter);
    if (!draft.subscription) { error.textContent = "This office has no existing CLI sign-in in the prototype. Choose another account."; return false; }
  } else {
    draft.newAccount ||= "account-" + crypto.getRandomValues(new Uint32Array(2)).join("-");
    draft.subscription = draft.newAccount;
  }
  const existing = findSubscription(draft.adapter, draft.subscription);
  if (!existing) return true;
  error.innerHTML = `This subscription already has a connection. ${setupLink(connectionPath + "/" + existing.id, "Open " + existing.name)}.`;
  return false;
}

function verifyDraft(draft, error) {
  if (!draft.name) { error.textContent = "Enter a connection name."; return false; }
  if (OFFICES[draft.office]?.status !== "Online") { error.textContent = "Choose an online office to simulate verification."; return false; }
  if (draft.method === "subscription") return verifySubscription(draft, error);
  if (draft.provider === "foundry") {
    const endpoint = checkFoundryFields(draft.endpoint, draft.deployments, error);
    if (!endpoint) return false;
    draft.endpoint = endpoint;
    return true;
  }
  const endpoint = normalizeEndpoint(draft.endpoint);
  if (!endpoint) { error.textContent = "Enter an HTTP or HTTPS base URL without embedded credentials or a fragment."; return false; }
  draft.endpoint = endpoint;
  return true;
}

function saveVerified(draft) {
  if (draft.method === "subscription") return registerSubscription(draft.adapter, draft.subscription, draft.name, draft.office)?.connection;
  const settings = {
    name: draft.name, provider: draft.provider, protocol: draft.protocol, endpoint: draft.endpoint, office: draft.office,
    authentication: draft.method,
  };
  return draft.provider === "foundry" ? saveFoundryConnection("", { ...settings, deployments: draft.deployments }) : saveApiConnection("", settings);
}

function readAuthentication(form, draft) {
  const values = Object.fromEntries([...new FormData(form)].map(([key, value]) => [key, value.trim()]));
  if (draft.provider === "foundry") values.deployments = readFoundryDeployments(form);
  return values;
}

function updateAuthenticationField(target, draft, repaint) {
  if (target.name === "method") {
    const root = target.closest("[data-provider-wizard]");
    Object.assign(draft, readAuthentication(target.form, draft));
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
  const data = stage === 0 ? { provider: form.elements.provider.value } : readAuthentication(form, draft);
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
    const deployments = root.querySelector(".foundry-deployments");
    if (deployments) mountFoundryRows(deployments);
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
