import { M, OFFICES, P, TEAMS } from "../data.js";
import { DEV_PROCESSES } from "../devproc-data.js";
import { resolve } from "../proc-data.js";
import { getOrgName } from "../state.js";
import { avStack, esc, hdr, ic, isPerson, memberIds, plural, sectionHead } from "../ui.js";

function organizationSummary(teams, offices) {
  const members = memberIds(), people = members.filter(isPerson).length;
  const projects = Object.values(P).filter((project) => !project.archived);
  const online = offices.filter((office) => office.status === "Online").length;
  const metrics = [
    ["Teams", "user-group", teams.length, "View org chart", "#/teams"],
    ["Members", "id", members.length, `${plural(people, "person", "people")} · ${plural(members.length - people, "agent", "agents")}`, "#/teams/members"],
    ["Active projects", "folder", projects.length, "View projects", "#/projects"],
    ["Offices", "office", offices.length, `${online} online · ${offices.length - online} offline`, "#/settings/offices"],
  ];
  return `<section class="org-overview-kpis" aria-label="Organization at a glance">${metrics.map(([label, icon, value, detail, href]) => `
    <a class="pj-kpi" href="${href}">
      <span class="pj-kpi-l">${ic(icon, "ic14")}${label}</span>
      <span class="pj-kpi-v"><b>${value}</b></span>
      <span class="pj-kpi-f">${detail}</span>
    </a>`).join("")}</section>`;
}

function howWeWork() {
  const scope = { type: "org", id: null };
  const guides = [
    ["Processes", "refresh", "Procedures for recurring work, reviews and approvals.", resolve(scope, "process").entries.length, "#/processes"],
    ["Standards", "scale", "Rules and conventions for building and running things.", resolve(scope, "standard").entries.length, "#/processes/standards"],
    ["Development processes", "files", "Project templates for roles, stages and documentation.", DEV_PROCESSES.filter((process) => process.status === "current").length, "#/dev-processes"],
  ];
  return `<section aria-labelledby="org-overview-guides">
    ${sectionHead({ id: "org-overview-guides", title: "How we work" })}
    <ul class="rows org-overview-rows" role="list">${guides.map(([title, icon, description, count, href]) => `
      <li class="linked">
        <span class="org-overview-icon">${ic(icon, "ic16")}</span>
        <div class="grow">
          <p class="rt"><a class="stretch" href="${href}">${title}</a><span class="sec">${count} current</span></p>
          <p class="rowline">${description}</p>
        </div>
        ${ic("chev-right", "ic16 chev")}
      </li>`).join("")}</ul>
  </section>`;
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

function pageOrganization() {
  const teams = Object.entries(TEAMS), offices = Object.values(OFFICES);
  const owner = Object.values(M).find((member) => member.owner);
  const headquarters = offices.find((office) => office.role === "HQ");
  return `<div class="org-overview-header">${hdr(getOrgName(), "Organization overview")}</div>
    <div class="org-overview">
      <dl class="org-overview-identity">
        ${owner ? `<div><dt>Owner</dt><dd>${esc(owner.name)}</dd></div>` : ""}
        ${headquarters ? `<div><dt>Headquarters</dt><dd>${esc(headquarters.name)} · ${esc(headquarters.machine)}</dd></div>` : ""}
      </dl>
      ${organizationSummary(teams, offices)}
      <div class="org-overview-sections">
        ${howWeWork()}
        ${organizationTeams(teams)}
      </div>
    </div>`;
}

export { pageOrganization };
