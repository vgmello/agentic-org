import { M, OFFICES } from "./data.js";

export const ADAPTERS = {
  claude: { name: "Claude Code", command: "claude", provider: "Anthropic", protocol: "anthropic", models: {
    "anthropic/claude-opus": "Claude Opus", "anthropic/claude-sonnet": "Claude Sonnet",
  } },
  codex: { name: "Codex", command: "codex", provider: "OpenAI", protocol: "openai", models: {
    "openai/gpt-6.1-sol": "gpt-6.1-sol",
  } },
  agy: { name: "Agy", command: "agy", provider: "Google Antigravity", protocol: "gemini", models: {
    "google/gemini-pro": "Gemini Pro", "google/gemini-flash": "Gemini Flash",
  } },
  gemini: { name: "Gemini CLI", command: "gemini", provider: "Google Gemini", protocol: "gemini", models: {
    "google/gemini-pro": "Gemini Pro", "google/gemini-flash": "Gemini Flash",
  } },
  basic: { name: "OpenAI API (basic)", provider: "OpenAI", protocol: "chat", models: {} },
};
export const PROTOCOLS = {
  anthropic: { name: "Anthropic Messages", example: "https://api.anthropic.com", models: ADAPTERS.claude.models },
  openai: { name: "OpenAI Responses", example: "https://api.openai.com/v1", models: ADAPTERS.codex.models },
  chat: { name: "OpenAI Chat Completions", example: "https://api.openai.com/v1", models: ADAPTERS.codex.models },
  gemini: { name: "Gemini API", example: "https://generativelanguage.googleapis.com", models: ADAPTERS.agy.models },
};
const kimiModels = { "moonshot/kimi-k3.1-pro": "Kimi K3.1 Pro" };
export const PROVIDER_OPTIONS = {
  anthropic: { name: "Anthropic", cli: ["claude"], protocols: ["anthropic"], models: ADAPTERS.claude.models },
  openai: { name: "OpenAI", cli: ["codex"], protocols: ["openai", "chat"], models: ADAPTERS.codex.models },
  google: { name: "Google Gemini", cli: ["agy", "gemini"], protocols: ["gemini"], models: ADAPTERS.agy.models },
  kimi: { name: "Kimi", cli: [], protocols: ["anthropic", "openai", "chat"], models: kimiModels },
  foundry: { name: "Microsoft Foundry", cli: [], protocols: ["anthropic"], models: ADAPTERS.claude.models },
  custom: { name: "Custom endpoint", cli: [], protocols: Object.keys(PROTOCOLS), models: { "custom/demo-model": "Custom demo model" } },
};

const storageKey = "agentic-org.v6.agent-runtimes.v1";
const previousKey = "agentic-org.v6.model-setup.v1";
const builtinId = (adapter) => "builtin-" + adapter;
const demoId = () => Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, "0")).join("");
const modelLabels = Object.assign({}, ...Object.values(PROVIDER_OPTIONS).map(({ models }) => models));
const detected = {
  hq: [{ adapter: "claude", subscription: "Workspace" }, { adapter: "codex", subscription: "Workspace" }, { adapter: "agy" }],
  studio: [{ adapter: "claude", subscription: "Workspace" }, { adapter: "codex" }, { adapter: "agy", subscription: "Workspace" }],
  linux: [{ adapter: "codex", subscription: "Workspace" }],
};

function subscriptionConnection(adapter, subscription, id) {
  const { provider } = ADAPTERS[adapter];
  return { id, adapter, subscription, mode: "subscription", name: provider + " " + subscription, offices: [] };
}

function builtinRuntime(adapter, connectionId, office) {
  return { id: builtinId(adapter), adapter, name: ADAPTERS[adapter].name, connectionIds: [connectionId], importedFrom: office };
}

function reconcileOffice(state, office) {
  const next = { ...state, connections: [...state.connections], runtimes: [...state.runtimes] };
  const results = [];
  for (const signal of detected[office] || []) {
    const { adapter, subscription } = signal;
    if (!subscription) {
      results.push({ adapter, status: "Sign-in required" });
      continue;
    }
    const previous = next.connections.find((item) => item.adapter === adapter && item.subscription === subscription);
    const connection = previous || subscriptionConnection(adapter, subscription, "local-" + adapter);
    const bound = {
      ...connection,
      offices: [...new Set([...connection.offices, office])],
      detectedAt: [...new Set([...(connection.detectedAt || []), office])],
    };
    if (previous) next.connections[next.connections.indexOf(previous)] = bound;
    else next.connections.push(bound);
    const runtime = next.runtimes.find((item) => item.id === builtinId(adapter));
    if (!runtime) next.runtimes.push(builtinRuntime(adapter, bound.id, office));
    results.push({ adapter, status: runtime && previous?.offices.includes(office) ? "Already imported" : "Imported", connectionId: bound.id });
  }
  return { next, results };
}

const oldAdapters = { anthropic: "claude", openai: "codex" };

function migratePool(profile, pool, referenced) {
  const adapters = [...new Set(pool.map(({ adapter }) => adapter))];
  return adapters.flatMap((adapter) => {
    if (profile.generatedFor && pool[0].subscription === "Workspace") {
      return [{ adapter, id: builtinId(adapter), useBuiltIn: true }];
    }
    if (profile.generatedFor && !referenced) return [];
    return [{
      id: adapters.length > 1 ? profile.id + "-" + adapter : profile.id,
      name: adapters.length > 1 ? profile.name + " · " + ADAPTERS[adapter].name : profile.name,
      adapter, description: profile.description,
      connectionIds: pool.filter((item) => item.adapter === adapter).map((item) => item.id),
    }];
  });
}

function migrateSetup(previous) {
  const empty = { connections: [], runtimes: [], assignments: {} };
  if (!Array.isArray(previous?.connections) || !Array.isArray(previous?.profiles)) return empty;
  const connections = previous.connections.filter((item) => oldAdapters[item.provider])
    .map(({ provider, ...item }) => ({ ...item, adapter: oldAdapters[provider], mode: "subscription" }));
  const byId = new Map(connections.map((item) => [item.id, item]));
  const assignments = Object.entries(previous.assignments || {});
  const runtimeIds = new Map();
  const runtimes = [];
  for (const profile of previous.profiles) {
    const referenced = assignments.some(([, assignment]) => assignment.profileId === profile.id);
    const pool = profile.connectionIds.map((id) => byId.get(id)).filter(Boolean);
    for (const { useBuiltIn, ...runtime } of migratePool(profile, pool, referenced)) {
      if (!useBuiltIn) runtimes.push(runtime);
      runtimeIds.set(profile.id + ":" + runtime.adapter, runtime.id);
    }
  }
  for (const [agent, { profileId, ...selection }] of assignments) {
    const adapter = oldAdapters[selection.modelId?.split("/")[0]];
    const runtimeId = runtimeIds.get(profileId + ":" + adapter);
    if (runtimeId) empty.assignments[agent] = { ...selection, runtimeId };
  }
  return { connections, runtimes, assignments: empty.assignments };
}

function readSetup() {
  try {
    const saved = JSON.parse(localStorage.getItem(storageKey));
    if (Array.isArray(saved?.connections) && Array.isArray(saved?.runtimes) && saved.assignments) return saved;
    const { next } = reconcileOffice(migrateSetup(JSON.parse(localStorage.getItem(previousKey))), "hq");
    return next;
  } catch {
    return reconcileOffice(migrateSetup(null), "hq").next;
  }
}

let setup = readSetup();
export const connections = () => setup.connections;
export const runtimes = () => setup.runtimes;
export const findConnection = (id) => connections().find((item) => item.id === id);
export const findRuntime = (id) => runtimes().find((item) => item.id === id);
export const modelName = (id) => modelLabels[id] || id;

function save(next) {
  localStorage.setItem(storageKey, JSON.stringify(next));
  setup = next;
}

export function discoverOffice(office) {
  if (OFFICES[office]?.status !== "Online") return null;
  const { next, results } = reconcileOffice(setup, office);
  save(next);
  return results;
}

export function isCompatible(adapter, connection) {
  if (!Object.hasOwn(ADAPTERS, adapter) || !connection) return false;
  if (connection.mode === "subscription") return connection.adapter === adapter;
  return connection.protocol === ADAPTERS[adapter].protocol;
}

export function connectionModels(connection) {
  if (connection.modelId) return [connection.modelId];
  if (connection.mode === "api") return Object.keys(PROVIDER_OPTIONS[connection.provider]?.models || PROTOCOLS[connection.protocol].models);
  const catalog = ADAPTERS[connection.adapter].models;
  // Demo tiers can expose different model sets on the same runtime.
  return connection.subscription === "Sandbox" ? Object.keys(catalog).slice(-1) : Object.keys(catalog);
}

export function connectionType(connection) {
  if (connection.mode !== "api") return ADAPTERS[connection.adapter].provider + " · " + connection.subscription + " subscription";
  const auth = connection.authentication === "entra" ? "Microsoft Entra ID" : "API key";
  return [PROVIDER_OPTIONS[connection.provider]?.name, PROTOCOLS[connection.protocol].name, auth].filter(Boolean).join(" · ");
}

export function findSubscription(adapter, subscription) {
  return connections().find((item) => item.adapter === adapter && item.subscription?.toLowerCase() === subscription.toLowerCase());
}

export function registerSubscription(adapter, subscription, name, office) {
  if (!ADAPTERS[adapter]?.command || !subscription || !name) return null;
  const existing = findSubscription(adapter, subscription);
  if (existing) return { existing };
  const connection = { ...subscriptionConnection(adapter, subscription, demoId()), name, offices: [office] };
  save({ ...setup, connections: [...connections(), connection] });
  return { connection };
}

export function normalizeEndpoint(value) {
  try {
    const url = new URL(value);
    if (!["http:", "https:"].includes(url.protocol) || url.username || url.password || url.hash) return null;
    return url.href;
  } catch {
    return null;
  }
}

export function saveApiConnection(id, { name, protocol, endpoint, office, ...settings }) {
  const current = findConnection(id);
  if (!name || !endpoint || !Object.hasOwn(PROTOCOLS, protocol)) return null;
  if (id && (current?.mode !== "api" || current.protocol !== protocol)) return null;
  const connection = { ...current, ...settings, id: id || demoId(), name, mode: "api", protocol, endpoint,
    offices: office ? [office] : current?.endpoint === endpoint ? current.offices : [] };
  const next = current ? connections().map((item) => item === current ? connection : item) : [...connections(), connection];
  save({ ...setup, connections: next });
  return connection;
}

export function connectionStatus(connection, office) {
  if (OFFICES[office]?.status !== "Online") return "Office offline";
  if (connection.offices.includes(office)) return "Ready";
  return connection.mode === "api" ? "Needs verification" : "Needs sign-in";
}

export function bindDemoConnection(id, office) {
  const connection = findConnection(id);
  if (!connection || OFFICES[office]?.status !== "Online" || connection.offices.includes(office)) return false;
  const bound = { ...connection, offices: [...connection.offices, office] };
  save({ ...setup, connections: connections().map((item) => item === connection ? bound : item) });
  return true;
}

export function saveRuntime(id, { name, adapter, description, connectionIds }) {
  const current = findRuntime(id);
  if (id && current?.adapter !== adapter) return null;
  if (!name || !connectionIds.length || !Object.hasOwn(ADAPTERS, adapter)) return null;
  if (new Set(connectionIds).size !== connectionIds.length ||
    !connectionIds.every((connectionId) => isCompatible(adapter, findConnection(connectionId)))) return null;
  const runtime = { ...current, id: id || demoId(), name, adapter, description, connectionIds };
  const next = current ? runtimes().map((item) => item === current ? runtime : item) : [...runtimes(), runtime];
  save({ ...setup, runtimes: next });
  return runtime;
}

export function availableModels(runtimeId, office) {
  const runtime = findRuntime(runtimeId);
  return runtime && office ? modelsForConnections(runtime.adapter, runtime.connectionIds, office) : new Map();
}

export function modelsForConnections(adapter, connectionIds, office) {
  const models = new Map();
  for (const id of connectionIds) {
    const connection = findConnection(id);
    if (!isCompatible(adapter, connection) || (office && connectionStatus(connection, office) !== "Ready")) continue;
    for (const model of connectionModels(connection)) {
      if (!models.has(model)) models.set(model, []);
      models.get(model).push(connection);
    }
  }
  return models;
}

export function agentsLosingModel(runtimeId, connectionIds) {
  const runtime = findRuntime(runtimeId);
  if (!runtime) return [];
  return Object.keys(M).filter((id) => {
    const selection = agentSelection(id);
    const office = M[id].setup?.office;
    return selection.runtimeId === runtimeId && availableModels(runtimeId, office).has(selection.modelId) &&
      !modelsForConnections(runtime.adapter, connectionIds, office).has(selection.modelId);
  });
}

export function agentSelection(agentId) {
  const agent = M[agentId];
  if (!agent?.setup || agent.builtin) return {};
  const saved = setup.assignments[agentId];
  if (saved) return saved;
  const { runtime, model } = agent.setup;
  const adapter = Object.keys(ADAPTERS).find((id) => ADAPTERS[id].name === runtime);
  const entry = Object.entries(ADAPTERS[adapter]?.models || {}).find(([, label]) => model.split(",")[0] === label);
  return entry ? { runtimeId: builtinId(adapter), modelId: entry[0] } : {};
}

function applyAgentSelection(agentId, selection) {
  const agent = M[agentId];
  if (!agent?.setup || agent.builtin) return;
  const { runtimeId, modelId, office, how } = selection;
  const runtime = findRuntime(runtimeId);
  if (!runtime || !Object.hasOwn(modelLabels, modelId) || !Object.hasOwn(OFFICES, office)) return;
  const label = modelName(modelId);
  if (agent.setup.model.split(",")[0] !== label) agent.setup.model = label;
  agent.setup.runtime = ADAPTERS[runtime.adapter].name;
  agent.setup.office = office;
  agent.setup.how = how;
  delete agent.setup.needs;
}

export function saveAgentSelection(agentId, selection) {
  save({ ...setup, assignments: { ...setup.assignments, [agentId]: selection } });
  applyAgentSelection(agentId, selection);
}

for (const [id, selection] of Object.entries(setup.assignments)) applyAgentSelection(id, selection);
