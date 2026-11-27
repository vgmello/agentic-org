import { M, OFFICES } from "./data.js";

export const PROVIDERS = {
  anthropic: { name: "Anthropic", runtime: "Claude Code", models: {
    "anthropic/claude-opus": "Claude Opus", "anthropic/claude-sonnet": "Claude Sonnet",
  } },
  openai: { name: "OpenAI", runtime: "Codex", models: {
    "openai/gpt-6.1-sol": "gpt-6.1-sol",
  } },
};
export const DEMO_SUBSCRIPTIONS = ["Workspace", "Backup", "Sandbox"];

const storageKey = "agentic-org.v6.model-setup.v1";
const demoId = () => Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, "0")).join("");
const initial = {
  connections: [
    { id: "anthropic-demo", name: "Anthropic Workspace", provider: "anthropic", subscription: "Workspace", offices: ["hq"] },
    { id: "openai-demo", name: "OpenAI Workspace", provider: "openai", subscription: "Workspace", offices: Object.keys(OFFICES) },
  ],
  profiles: [],
  assignments: {},
};

function defaultProfile(connection) {
  return { id: connection.id, name: connection.name, description: "", generatedFor: connection.id, connectionIds: [connection.id] };
}

initial.profiles = initial.connections.map(defaultProfile);
let setup = initial;
try {
  const saved = JSON.parse(localStorage.getItem(storageKey));
  if (Array.isArray(saved?.connections) && Array.isArray(saved?.profiles) && saved.assignments) setup = saved;
} catch { /* A fresh demo is available if browser storage cannot be read. */ }

export const connections = () => setup.connections;
export const profiles = () => setup.profiles;
export const findConnection = (id) => connections().find((item) => item.id === id);
export const findProfile = (id) => profiles().find((item) => item.id === id);
export const modelName = (id) => PROVIDERS[id?.split("/")[0]]?.models[id] || id;

function save(next) {
  localStorage.setItem(storageKey, JSON.stringify(next));
  setup = next;
}

export function registerConnection(provider, subscription, name) {
  if (!Object.hasOwn(PROVIDERS, provider) || !DEMO_SUBSCRIPTIONS.includes(subscription) || !name) return null;
  const existing = connections().find((item) => item.provider === provider && item.subscription === subscription);
  if (existing) return { existing };
  const connection = { id: demoId(), name, provider, subscription, offices: [] };
  save({ ...setup, connections: [...connections(), connection], profiles: [...profiles(), defaultProfile(connection)] });
  return { connection };
}

export function connectionStatus(connection, office) {
  if (OFFICES[office]?.status !== "Online") return "Office offline";
  return connection.offices.includes(office) ? "Ready" : "Needs sign-in";
}

export function bindDemoConnection(id, office) {
  const connection = findConnection(id);
  if (!connection || connectionStatus(connection, office) !== "Needs sign-in") return false;
  const bound = { ...connection, offices: [...connection.offices, office] };
  save({ ...setup, connections: connections().map((item) => item === connection ? bound : item) });
  return true;
}

export function saveProfile(id, name, description, connectionIds) {
  const current = findProfile(id);
  if ((id && (!current || current.generatedFor)) || !name || !connectionIds.length || connectionIds.length > 64 ||
    new Set(connectionIds).size !== connectionIds.length || !connectionIds.every(findConnection)) return null;
  const profile = { id: id || demoId(), name, description, connectionIds };
  save({ ...setup, profiles: current ? profiles().map((item) => item === current ? profile : item) : [...profiles(), profile] });
  return profile;
}

export function availableModels(profileId, office) {
  return modelsForConnections(findProfile(profileId)?.connectionIds || [], office);
}

function modelsForConnections(connectionIds, office) {
  const models = new Map();
  for (const id of connectionIds) {
    const connection = findConnection(id);
    if (!connection || connectionStatus(connection, office) !== "Ready") continue;
    for (const model of Object.keys(PROVIDERS[connection.provider].models)) {
      if (!models.has(model)) models.set(model, []);
      models.get(model).push(connection);
    }
  }
  return models;
}

export function agentsLosingModel(profileId, connectionIds) {
  if (!profileId) return [];
  return Object.keys(setup.assignments).filter((id) => {
    const { profileId: assigned, modelId, office } = setup.assignments[id];
    return assigned === profileId && availableModels(profileId, office).has(modelId) &&
      !modelsForConnections(connectionIds, office).has(modelId);
  });
}

export function agentSelection(agentId) {
  const agent = M[agentId];
  if (!agent?.setup || agent.builtin) return {};
  const saved = setup.assignments[agentId];
  if (saved) return saved;
  const { runtime, model } = agent.setup;
  const provider = Object.keys(PROVIDERS).find((id) => PROVIDERS[id].runtime === runtime);
  const option = Object.entries(PROVIDERS[provider]?.models || {}).find(([, label]) => model.split(",")[0] === label);
  return option ? { profileId: `${provider}-demo`, modelId: option[0] } : {};
}

function applyAgentSelection(agentId, selection) {
  const agent = M[agentId];
  if (!agent?.setup || agent.builtin) return;
  const { modelId, office, how } = selection;
  const provider = PROVIDERS[modelId?.split("/")[0]];
  const label = provider?.models[modelId];
  if (!label || !Object.hasOwn(OFFICES, office)) return;
  if (agent.setup.model.split(",")[0] !== label) agent.setup.model = label;
  agent.setup.runtime = provider.runtime;
  agent.setup.office = office;
  agent.setup.how = how;
  delete agent.setup.needs;
}

export function saveAgentSelection(agentId, selection) {
  save({ ...setup, assignments: { ...setup.assignments, [agentId]: selection } });
  applyAgentSelection(agentId, selection);
}

for (const [id, selection] of Object.entries(setup.assignments)) applyAgentSelection(id, selection);
