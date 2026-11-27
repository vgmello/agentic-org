import { M, OFFICES, officeName } from "../data.js";
import { DEMO_SUBSCRIPTIONS, PROVIDERS, agentSelection, agentsLosingModel, availableModels, bindDemoConnection, connectionStatus, connections, findConnection, findProfile, modelName, profiles, registerConnection, saveAgentSelection, saveProfile } from "../model-setup-data.js";
import { crumbs, esc, hdr, ic, linkTabs, pill, plural, toast } from "../ui.js";

const base = "#/settings/agents";
const connectionPath = base + "/connections";
const profilePath = base + "/profiles";
const titles = { connections: "LLM provider connections", profiles: "Model profiles" };
const option = (value, label, selected) => `<option value="${esc(value)}"${value === selected ? " selected" : ""}>${esc(label)}</option>`;

export function agentSetupTabs(active = "") {
  return `<div class="model-setup-tabs">${linkTabs(base, [["", "Agents"], ["connections", titles.connections], ["profiles", titles.profiles]], active, "Agent setup sections")}</div>`;
}

function setupLink(href, name, classes = "link") {
  return `<a class="${classes}" href="${esc(href)}">${esc(name)}</a>`;
}

function collectionList(section) {
  if (section === "connections") {
    return `<p class="desc">Manage the subscriptions agents use to run models. Sign in to each connection on the offices that need it.</p>
      <ul class="rows model-setup-list" role="list">${connections().map((connection) => {
        const provider = PROVIDERS[connection.provider];
        const ready = Object.keys(OFFICES).filter((office) => connectionStatus(connection, office) === "Ready").length;
        return `<li><div class="grow"><p class="rt">${setupLink(connectionPath + "/" + connection.id, connection.name, "model-setup-name")}</p>
          <p class="meta">${esc(provider.name)} · ${esc(provider.runtime)} · ${esc(connection.subscription)} subscription</p></div>
          ${pill(ready ? plural(ready, "office ready", "offices ready") : "Needs sign-in", ready ? "green" : "amber")}</li>`;
      }).join("")}</ul>`;
  }
  return `<p class="desc">A model profile sets which connections an agent tries first. Each agent chooses its model separately.</p>
    <ul class="rows model-setup-list" role="list">${profiles().map((profile) => `<li><div class="grow">
      <p class="rt">${setupLink(profilePath + "/" + profile.id, profile.name, "model-setup-name")}</p>
      <p class="meta">${profile.connectionIds.map((id) => esc(findConnection(id).name)).join(" → ")}</p>
    </div>${profile.generatedFor ? pill("Default profile", "gray") : pill(plural(profile.connectionIds.length, "connection", "connections"), "gray")}</li>`).join("")}</ul>`;
}

function connectionForm() {
  return `<form class="form model-setup-form" data-model-setup="connection">
    <p class="desc">Choose a demo subscription. Creating a connection also creates its default model profile.</p>
    <div><label for="connection-provider">Provider</label><select class="field" id="connection-provider" name="provider" required>
      ${option("", "Choose a provider")}${Object.entries(PROVIDERS).map(([id, provider]) => option(id, provider.name)).join("")}</select></div>
    <div><label for="connection-subscription">Demo subscription</label><select class="field" id="connection-subscription" name="subscription" required>
      ${option("", "Choose a subscription")}${DEMO_SUBSCRIPTIONS.map((name) => option(name, name)).join("")}</select></div>
    <div><label for="connection-name">Connection name</label><input class="field" id="connection-name" name="name" maxlength="80" required></div>
    <div class="model-setup-error" role="alert"></div>
    <div class="model-setup-actions"><button class="btn primary" type="submit">Create connection</button>${setupLink(connectionPath, "Cancel")}</div>
  </form>`;
}

function connectionDetail(connection) {
  const provider = PROVIDERS[connection.provider];
  const defaultModelProfile = profiles().find((profile) => profile.generatedFor === connection.id);
  return `<section class="section model-setup-detail" aria-labelledby="connection-summary">
    <h2 id="connection-summary">Connection details</h2>
    <dl class="dl"><dt>Provider</dt><dd>${esc(provider.name)}</dd><dt>Runtime</dt><dd>${esc(provider.runtime)}</dd>
      <dt>Demo subscription</dt><dd>${esc(connection.subscription)}</dd>
      <dt>Default model profile</dt><dd>${setupLink(profilePath + "/" + defaultModelProfile.id, defaultModelProfile.name)}</dd></dl>
  </section>
  <section class="section model-setup-detail" aria-labelledby="connection-offices">
    <h2 id="connection-offices">Office sign-in</h2>
    <p class="desc">Simulate sign-in to see the models this subscription makes available in each office.</p>
    <div class="model-setup-error" id="connection-bind-error" role="alert"></div>
    <ul class="rows model-setup-list" role="list">${Object.entries(OFFICES).map(([id, office]) => {
      const status = connectionStatus(connection, id);
      return `<li><div class="grow" tabindex="-1" data-office-status="${id}"><p class="rt">${esc(office.name)}</p>
        <p class="meta">${esc(status)}${status === "Ready" ? " · " + Object.values(provider.models).map(esc).join(", ") : ""}</p></div>
        ${status === "Needs sign-in" ? `<form data-model-setup="binding" data-connection="${esc(connection.id)}" data-office="${id}">
          <button class="btn outline" type="submit" aria-label="Simulate sign-in for ${esc(office.name)}">Simulate sign-in</button></form>` : ""}
      </li>`;
    }).join("")}</ul>
  </section>`;
}

function profileForm(profile) {
  return `<form class="form model-setup-form" data-model-setup="profile" data-profile="${esc(profile?.id || "")}">
    <div><label for="model-profile-name">Profile name</label><input class="field" id="model-profile-name" name="name" maxlength="80" value="${esc(profile?.name || "")}" required></div>
    <div><label for="model-profile-description">Description <span class="muted">(optional)</span></label><textarea class="field" id="model-profile-description" name="description" rows="2" maxlength="240">${esc(profile?.description || "")}</textarea></div>
    <fieldset class="model-setup-order" aria-describedby="connection-order-help">
      <legend>Connection priority</legend>
      <p class="help" id="connection-order-help">Agents try connections from top to bottom. Each connection must support the agent’s chosen model.</p>
      <ol data-profile-order aria-label="Connection priority" role="list"></ol>
      <p class="model-setup-status" data-order-status role="status"></p>
      <div class="model-setup-actions"><select class="field" aria-label="Connection to add" data-profile-candidate></select>
        <button class="btn outline" type="button" data-profile-action="add">Add connection</button></div>
    </fieldset>
    <p class="model-setup-error" data-profile-impact role="status"></p>
    <div class="model-setup-error" role="alert"></div>
    <div class="model-setup-actions"><button class="btn primary" type="submit">${profile ? "Save profile" : "Create profile"}</button>${setupLink(profilePath, "Cancel")}</div>
  </form>`;
}

function defaultProfileDetail(profile) {
  const connection = findConnection(profile.generatedFor);
  return `<section class="section model-setup-detail" aria-labelledby="default-profile-connection">
    <h2 id="default-profile-connection">Connection</h2>
    <p class="desc">This default profile was created when its connection was registered. Create a custom profile to choose a different connection order.</p>
    <p>${setupLink(connectionPath + "/" + connection.id, connection.name)}</p>
    <div class="model-setup-actions">${setupLink(profilePath + "/new", "New model profile", "btn outline")}</div>
  </section>`;
}

export function modelSetupPage(section, id) {
  const isConnection = section === "connections";
  const path = isConnection ? connectionPath : profilePath;
  const title = titles[section];
  if (!id) {
    const create = isConnection ? "New connection" : "New model profile";
    return { header: hdr(title, "", setupLink(path + "/new", create, "btn primary")), body: agentSetupTabs(section) + collectionList(section) };
  }
  const item = isConnection ? findConnection(id) : findProfile(id);
  const name = id === "new" ? (isConnection ? "New LLM provider connection" : "New model profile") : item?.name;
  if (!name) return null;
  const header = crumbs([[base, "Agent setup"], [path, title], [null, name]]) + hdr(name, item?.generatedFor ? "Default model profile" : "");
  const body = isConnection ? (item ? connectionDetail(item) : connectionForm()) : (item?.generatedFor ? defaultProfileDetail(item) : profileForm(item));
  return { header, body };
}

function renderOrder(form, selected) {
  form.querySelector("[data-profile-order]").innerHTML = selected.map((id, index) => {
    const name = findConnection(id).name;
    const control = (action, label, disabled = false) => `<button class="btn outline" type="button" data-profile-action="${action}" aria-label="${label} ${esc(name)}"${disabled ? " disabled" : ""}>${label}</button>`;
    return `<li data-connection="${esc(id)}"><span class="model-setup-position" aria-hidden="true">${index + 1}</span><span class="model-setup-name">${esc(name)}</span>
      <div class="model-setup-actions">${control("up", "Move up", index === 0)}${control("down", "Move down", index === selected.length - 1)}${control("remove", "Remove")}</div></li>`;
  }).join("");
  const remaining = connections().filter((connection) => !selected.includes(connection.id));
  form.querySelector("[data-profile-candidate]").innerHTML = option("", remaining.length ? "Choose a connection" : "All connections added") +
    remaining.map((connection) => option(connection.id, connection.name)).join("");
  form.querySelector('[data-profile-action="add"]').disabled = !remaining.length || selected.length >= 64;
  const affected = agentsLosingModel(form.dataset.profile, selected).map((id) => M[id].name);
  form.querySelector("[data-profile-impact]").textContent = affected.length
    ? `No ready connection for the current model after saving: ${affected.join(", ")}.`
    : "";
}

function mountProfileForm(form) {
  const selected = [...(findProfile(form.dataset.profile)?.connectionIds || [])];
  const candidate = form.querySelector("[data-profile-candidate]");
  renderOrder(form, selected);
  form.addEventListener("click", (event) => {
    const button = event.target.closest("[data-profile-action]");
    if (!button) return;
    const action = button.dataset.profileAction;
    const id = button.closest("[data-connection]")?.dataset.connection || candidate.value;
    if (!id) { candidate.focus(); return; }
    const index = selected.indexOf(id);
    if (action === "add") selected.push(id);
    else if (action === "remove") selected.splice(index, 1);
    else {
      const target = index + (action === "up" ? -1 : 1);
      [selected[index], selected[target]] = [selected[target], id];
    }
    renderOrder(form, selected);
    const row = form.querySelector(`[data-connection="${CSS.escape(id)}"]`);
    const next = row?.querySelector(`[data-profile-action="${action}"]:enabled`) ||
      row?.querySelector('[data-profile-action]:enabled') || candidate;
    next.focus();
    form.querySelector("[data-order-status]").textContent = action === "remove" ? `${findConnection(id).name} removed.` :
      `${findConnection(id).name}, position ${selected.indexOf(id) + 1} of ${selected.length}.`;
    form.querySelector('[role="alert"]').textContent = "";
  });
  return selected;
}

export function mountModelSetup(main, rerender) {
  const forms = main.querySelectorAll("form[data-model-setup]");
  for (const form of forms) {
    const kind = form.dataset.modelSetup;
    const selected = kind === "profile" ? mountProfileForm(form) : null;
    const error = form.querySelector('[role="alert"]') || main.querySelector("#connection-bind-error");
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      error.textContent = "";
      const values = new FormData(form);
      try {
        if (kind === "binding") {
          const { connection, office } = form.dataset;
          if (!bindDemoConnection(connection, office)) return;
          rerender();
          main.querySelector(`[data-office-status="${CSS.escape(office)}"]`)?.focus();
          toast(`Demo sign-in complete for ${officeName(office)}.`, "check-circle");
        } else if (kind === "connection") {
          const result = registerConnection(values.get("provider"), values.get("subscription"), values.get("name").trim());
          if (!result) { error.textContent = "Enter a connection name and choose a demo subscription."; return; }
          if (result.existing) {
            error.innerHTML = `This subscription is already registered. ${setupLink(connectionPath + "/" + result.existing.id, "Open " + result.existing.name)}.`;
            return;
          }
          location.hash = connectionPath + "/" + result.connection.id;
          toast("Connection and default model profile created.", "check-circle");
        } else {
          const profile = saveProfile(form.dataset.profile, values.get("name").trim(), values.get("description").trim(), selected);
          if (!profile) { error.textContent = "Enter a name and add at least one connection."; return; }
          location.hash = profilePath;
          toast(`Saved model profile ${profile.name}.`, "check-circle");
        }
      } catch {
        error.textContent = "Couldn’t save to this browser. Check that browser storage is available and try again.";
      }
    });
  }
}

function modelOptions(profileId, office, selected) {
  const models = availableModels(profileId, office);
  return option("", "Choose a model", selected || "") +
    (selected && !models.has(selected) ? option(selected, modelName(selected) + " · unavailable", selected) : "") +
    [...models.keys()].map((id) => option(id, modelName(id), selected)).join("");
}

function routeMessage(profileId, office, modelId) {
  if (!office) return "Choose an office to see which models are available there.";
  if (!profileId) return "Choose a model profile to see its available models.";
  if (OFFICES[office]?.status !== "Online") return "This office is offline.";
  const models = availableModels(profileId, office);
  if (!models.size) return "Sign in to a connection from this profile at the selected office.";
  if (!modelId) return "Choose a model to see which connection will be tried first.";
  const routes = models.get(modelId);
  if (!routes) return "This profile has no ready connection for the selected model at this office.";
  const [first, ...fallbacks] = routes;
  return `${PROVIDERS[first.provider].runtime} via ${first.name}${fallbacks.length ? " · Same-model fallback: " + fallbacks.map((item) => item.name).join(", ") : ""}.`;
}

export function agentModelFields(id) {
  if (M[id].builtin) return `<div><p class="lbl">Model</p><p>${esc(M[id].setup.model)}</p></div>`;
  const { profileId, modelId } = agentSelection(id);
  const { office } = M[id].setup;
  return `<div><label for="s-profile">Model profile</label><select class="field" id="s-profile">
    ${option("", "Choose a profile", profileId || "")}${profiles().map((profile) => option(profile.id, profile.name, profileId)).join("")}</select>
    <div class="help model-setup-manage">${setupLink(profilePath, "Manage model profiles")}${setupLink(connectionPath, "Manage LLM provider connections")}</div></div>
    <div><label for="s-model">Model</label><select class="field" id="s-model" aria-describedby="s-model-route">${modelOptions(profileId, office, modelId)}</select>
      <p class="help" id="s-model-route" role="status">${esc(routeMessage(profileId, office, modelId))}</p>
      <p class="model-setup-error" id="s-model-error" role="alert"></p></div>`;
}

export function updateAgentModelFields(control) {
  if (!["s-profile", "s-office", "s-model"].includes(control.id)) return;
  const fields = control.closest(".form");
  const profile = fields?.querySelector("#s-profile"), model = fields?.querySelector("#s-model");
  if (!profile || !model) return;
  const office = fields.querySelector("#s-office").value;
  if (control !== model) {
    const selected = availableModels(profile.value, office).has(model.value) ? model.value : "";
    model.innerHTML = modelOptions(profile.value, office, selected);
  }
  fields.querySelector("#s-model-error").textContent = "";
  fields.querySelector("#s-model-route").textContent = routeMessage(profile.value, office, model.value);
}

function readModelSelection(id, office) {
  const profile = document.getElementById("s-profile"), model = document.getElementById("s-model");
  const { profileId, modelId } = agentSelection(id);
  const sameRoute = office.value === M[id].setup.office && profile.value === profileId && model.value === modelId;
  const ready = availableModels(profile.value, office.value).has(model.value);
  if (office.value && profile.value && model.value && (sameRoute || ready)) {
    return { profileId: profile.value, modelId: model.value };
  }
  const field = !office.value ? office : !profile.value ? profile : model;
  field.focus();
  document.getElementById("s-model-error").textContent = "Choose an office, profile, and model with a ready connection.";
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
