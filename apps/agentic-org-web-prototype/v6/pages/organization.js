import { M, OFFICES, P, TEAMS } from "../data.js";
import { parsePlace, placeKey, placeLabel } from "../proc-data.js";
import { getOrgName, qs } from "../state.js";
import { avStack, esc, hdr, ic, isPerson, linkTabs, memberIds, plural, sectionHead, sectionTabs } from "../ui.js";
import { pageDevProcesses } from "./dev-processes.js";
import { organizationProcesses } from "./processes.js";
import { officesSection } from "./updates.js";

function organizationSummary(teams, offices) {
  const members = memberIds(), people = members.filter(isPerson).length;
  const projects = Object.values(P).filter((project) => !project.archived);
  const online = offices.filter((office) => office.status === "Online").length;
  const metrics = [
    ["Teams", "user-group", teams.length, "View org chart", "#/teams"],
    ["Members", "id", members.length, `${plural(people, "person", "people")} · ${plural(members.length - people, "agent", "agents")}`, "#/teams/members"],
    ["Active projects", "folder", projects.length, "View projects", "#/projects"],
    ["Offices", "office", offices.length, `${online} online · ${offices.length - online} offline`, "#/organization/offices"],
  ];
  return `<section class="org-overview-kpis" aria-label="Organization at a glance">${metrics.map(([label, icon, value, detail, href]) => `
    <a class="pj-kpi" href="${href}">
      <span class="pj-kpi-l">${ic(icon, "ic14")}${label}</span>
      <span class="pj-kpi-v"><b>${value}</b></span>
      <span class="pj-kpi-f">${detail}</span>
    </a>`).join("")}</section>`;
}

function organizationTeams(teams) {
  const right = `<a class="link" href="#/teams/all">All teams${ic("chev-right", "ic16")}</a>`;
  return `<section aria-labelledby="org-overview-teams">
    ${sectionHead({ id: "org-overview-teams", title: "Teams", right })}
    ${teams.length ? `<ul class="rows org-overview-rows" role="list">${teams.map(([id, team]) => `
      <li class="linked">
        <div class="grow">
          <p class="rt"><a class="stretch" href="#/teams/${encodeURIComponent(id)}">${esc(team.name)}</a></p>
          <p class="rowline">${esc(team.purpose)}</p>
          <p class="org-overview-team-meta">${M[team.lead] ? `Lead ${esc(M[team.lead].name)} · ` : ""}${plural(team.members.length, "member", "members")}</p>
        </div>
        <span class="org-overview-roster" aria-hidden="true">${avStack(team.members, 3)}</span>
        ${ic("chev-right", "ic16 chev")}
      </li>`).join("")}</ul>` : '<p class="empty-row">No teams yet.</p>'}
  </section>`;
}

function overviewBody() {
  const teams = Object.entries(TEAMS), offices = Object.values(OFFICES);
  const owner = Object.values(M).find((member) => member.owner);
  const headquarters = offices.find((office) => office.role === "HQ");
  return `<div class="org-overview">
    <dl class="org-overview-identity">
      ${owner ? `<div><dt>Owner</dt><dd>${esc(owner.name)}</dd></div>` : ""}
      ${headquarters ? `<div><dt>Headquarters</dt><dd>${esc(headquarters.name)} · ${esc(headquarters.machine)}</dd></div>` : ""}
    </dl>
    ${organizationSummary(teams, offices)}
    ${organizationTeams(teams)}
  </div>`;
}

const SECTIONS = [
  ["", "Overview"],
  ["offices", "Offices"],
  ["processes", "Processes"],
  ["standards", "Standards"],
  ["development-processes", "Development processes"],
];
const documentKind = (tab) => tab === "processes" ? "process" : tab === "standards" ? "standard" : null;
const officeTitle = { releases: "Releases", history: "Update history" };

function organizationTitle(tab = "", detail) {
  const section = SECTIONS.find(([key]) => key === tab);
  if (!section) return "Not found";
  if (!tab) return "Organization overview";
  const kind = documentKind(tab);
  if (kind) return `${placeLabel(parsePlace(qs().get("show")))} · ${section[1]}`;
  if (tab === "offices" && Object.hasOwn(officeTitle, detail)) return `Offices · ${officeTitle[detail]}`;
  return section[1];
}

function pageOrganization(tab = "", detail) {
  if (!SECTIONS.some(([key]) => key === tab)) return null;
  const kind = documentKind(tab);
  const scope = parsePlace(kind ? qs().get("show") : null);
  const query = scope.type === "org" ? "" : `?show=${encodeURIComponent(placeKey(scope))}`;
  const tabs = SECTIONS.map(([key, label]) => documentKind(key) ? [key + query, label] : [key, label]);
  const navigation = linkTabs("#/organization", tabs, tab + (kind ? query : ""), "Organization views");
  const body = kind ? organizationProcesses(kind, scope)
    : tab === "offices" ? officesSection(detail).body
    : tab === "development-processes" ? pageDevProcesses().body
    : overviewBody();
  return `<div class="section-header organization-header">
    ${hdr(getOrgName(), "Organization")}
    ${sectionTabs(navigation)}
  </div>${tab ? `<div class="settings-body organization-tab-body">${body}</div>` : body}`;
}

export { organizationTitle, pageOrganization };
