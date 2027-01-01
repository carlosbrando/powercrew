// The screens: Talk, Requests, a request, the Mac, and the one that connects a new phone.

import { useLayoutEffect, useRef, useState } from "./lib/hooks.js";
import { canNotify, choose, memory, open, pair, project, state, touch, turnOnNotices } from "./link.js";
import { Card, Field, File, html, Icon, Sheet, since, Words } from "./parts.js";
import { ago, say } from "./words.js";

// The conversations are no requests for the owner, unless one of them needs an answer.
const isChat = (id) => state.news.projects.some(({ chat }) => chat === id);
const lines = () => state.news.requests.filter(({ id, card }) => card || !isChat(id));
const lineOf = (id) => state.news?.requests.find((line) => line.id === id);

const Command = ({ children }) => html`<code>${children}</code>`;
const Empty = ({ title, text, children }) => html`<div class="empty"><h2>${title}</h2><p>${text}</p>${children}</div>`;
const Sentence = ({ doing, says }) =>
  (doing || says) && html`<p class=${`doing ${doing && !state.asked ? "live" : ""}`}>${doing || says}</p>`;

// --- Talk

export function Talk() {
  const scroller = useRef();
  const isAtEnd = useRef(true);
  const toEnd = () => {
    if (isAtEnd.current && scroller.current) scroller.current.scrollTop = scroller.current.scrollHeight;
  };
  useLayoutEffect(toEnd);
  if (!state.news) return html`<main />`;
  const here = project();
  if (!here) {
    return html`<main>
      <${Empty} title=${say("noProject")} text=${say("noProjectMore")}><${Command}>powercrew project add .<//><//>
    </main>`;
  }
  const scrolled = ({ target }) =>
    (isAtEnd.current = target.scrollHeight - target.scrollTop - target.clientHeight < 40);
  const [first, ...others] = lines().filter(({ card }) => card);
  const view = state.requests[here.chat];
  return html`
    ${
      first &&
      html`<div class="pinned">
      <${Card} key=${first.card.id} card=${first.card} title=${first.title} request=${first.id} />
      ${others.length > 0 && html`<a class="link" href="#/requests">${say("more", others.length)}</a>`}
    </div>`
    }
    <main class="talk" ref=${scroller} onScroll=${scrolled} onLoadCapture=${toEnd}>
      <${FirstTime} />
      ${view?.words.length || first ? null : html`<${Empty} title=${say("ask")} text=${say("askMore")} />`}
      <${Words} id=${here.chat} />
      <${Sentence} doing=${view?.doing} says=${lineOf(here.chat)?.says} />
    </main>
    <${Field} key=${here.chat} request=${here.chat} hint=${say("field")} busy=${Boolean(view?.doing)} />
  `;
}

export function Projects() {
  const all = state.news?.projects ?? [];
  if (all.length < 2) return null;
  const change = ({ target }) => choose(Number(target.value));
  return html`<select aria-label=${say("project")} value=${project().id} onChange=${change}>
    ${all.map(({ id, name }) => html`<option value=${id}>${name}</option>`)}
  </select>`;
}

// What is missing before notices arrive: the home screen on an iPhone, and the yes of the owner.
function FirstTime() {
  const [hidden, hide] = useState(memory.get("no-notices"));
  const isInSafari = navigator.standalone === false && navigator.maxTouchPoints > 0;
  if (isInSafari) return html`<section class="card"><h2>${say("home")}</h2><p>${say("homeMore")}</p></section>`;
  if (hidden || !canNotify() || Notification.permission !== "default") return null;
  const no = () => (memory.set("no-notices", true), hide(true));
  const yes = async () => {
    if (await turnOnNotices()) touch({ do: "test_notice" });
    hide(true);
  };
  return html`<section class="card">
    <h2>${say("mayI")}</h2>
    <p>${say("mayIMore")}</p>
    <button class="wide main" onClick=${yes}>${say("turnOn")}</button>
    <button class="wide" onClick=${no}>${say("notNow")}</button>
  </section>`;
}

// --- Requests

const GROUPS = ["needs_you", "working", "landing", "waiting", "done", "dropped"];

export function Requests() {
  if (!state.news) return html`<main />`;
  const all = lines();
  if (!all.length) return html`<main><${Empty} title=${say("nothing")} text=${say("nothingMore")} /></main>`;
  const several = state.news.projects.length > 1;
  const nameOf = (id) => state.news.projects.find((project) => project.id === id)?.name;
  const row = ({ id, title, says, card, project, since: at }) => html`<a class="row" key=${id} href=${`#/r/${id}`}>
    <div>
      <strong>${title}</strong>
      <span>${card?.text ?? says}</span>
      ${several && html`<small>${nameOf(project)}</small>`}
    </div>
    ${since(at)}<${Icon} name="open" />
  </a>`;
  const groups = GROUPS.map((name) => [name, all.filter(({ group }) => group === name)]).filter(
    ([, some]) => some.length,
  );
  return html`<main>
    ${groups.map(
      ([name, some]) => html`<section key=${name} class=${name}>
      <h2>${say(name)}</h2>
      <div class="list">${some.map(row)}</div>
    </section>`,
    )}
  </main>`;
}

// --- A request

const SURE = { drop: ["dropSure", "dropMore"], undo: ["undoSure", "undoMore"] };

export function Request({ id }) {
  const [asks, askFor] = useState(null);
  const [told, tellWhy] = useState("");
  const [waits, wait] = useState(false);
  const [view, line] = [state.requests[id], lineOf(id)];
  if (view === null) return html`<main><${Empty} title=${say("gone")} /></main>`;
  if (!view && !line) return html`<main />`;

  const act = async (act) => {
    wait(true);
    tellWhy("");
    const { no, request } = await touch(act);
    wait(false);
    if (no) tellWhy(no);
    else if (request) open(request);
  };
  const ask = (name) => (SURE[name] ? askFor(name) : act({ do: name, request: id }));
  const steps = view?.steps ?? [];
  const film = [...steps].reverse().flatMap(({ files }) => files.filter(({ kind }) => kind !== "text"))[0];
  const over = line ? ["done", "dropped"].includes(line.group) : !view?.doing;
  const game = state.news.projects.find(({ id }) => id === line?.project);
  const play = line?.group === "done" && game?.play;
  const button = (name, press, off = false, look = "") =>
    html`<button key=${name} class=${look} disabled=${waits || off} onClick=${press}>${say(name)}</button>`;
  const hint = line?.card?.takes_words ? "fieldCard" : over ? "fieldOver" : "fieldHere";

  return html`
    <main class="request">
      <h1>${line?.title ?? say("request")}</h1>
      ${!line?.card && html`<${Sentence} doing=${view?.doing} says=${line?.says} />`}
      ${line?.card && html`<${Card} key=${line.card.id} card=${line.card} />`}
      ${film && html`<${File} key=${film.id} file=${film} first />`}
      <div class="choices">
        ${play && button("play", () => act({ do: "play", project: game.id }), play.running, "main")}
        ${view?.can.map((name) => button(name, () => ask(name)))}
      </div>
      ${play && html`<p class="note">${play.says}</p>`}
      ${told && html`<p class="note" role="alert">${told}</p>`}
      ${view?.understood && html`<h2>${say("understood")}</h2><p class="text">${view.understood}</p>`}
      <h2>${say("said")}</h2>
      <${Words} id=${id} />
      ${
        steps.length > 0 &&
        html`<h2>${say("how")}</h2>
        <div class="list">${steps.map((step) => html`<${Step} step=${step} film=${film} />`)}</div>`
      }
      ${view && html`<${Details} view=${view} />`}
    </main>
    <${Field} key=${id} request=${id} hint=${say(hint)} busy=${Boolean(view?.doing)} />
    ${
      asks &&
      html`<${Sheet}
      title=${say(SURE[asks][0])}
      text=${say(SURE[asks][1])}
      action=${say(asks)}
      danger
      onDone=${() => act({ do: asks, request: id })}
      onClose=${() => askFor(null)}
    />`
    }
  `;
}

function Step({ step: { name, light, says, took, files }, film }) {
  const others = files.filter(({ id }) => id !== film?.id);
  return html`<div class="row step">
    <span class=${`light ${light}`}>${light !== "running" && html`<${Icon} name=${light} />`}</span>
    <div>
      <strong>${name}</strong>
      <span>${says}</span>
      ${others.map((file) => html`<${File} key=${file.id} file=${file} />`)}
    </div>
    ${took !== null && html`<time>${took < 60 ? `${took} s` : `${Math.round(took / 60)} min`}</time>`}
  </div>`;
}

// The only place for the words of programmers.
function Details({ view: { details, words } }) {
  const told = words.filter(({ who }) => who === "service");
  if (!details.branch && !details.pull && !told.length) return null;
  return html`<details>
    <summary>${say("details")}<${Icon} name="open" /></summary>
    ${
      details.pull &&
      html`<p><a class="link" href=${details.pull} target="_blank" rel="noreferrer">${say("detailsPull")}</a></p>`
    }
    ${details.branch && html`<p>${say("detailsBranch")} <code>${details.branch}</code></p>`}
    ${told.length > 0 && html`<h3>${say("detailsService")}</h3>`}
    ${told.map(({ id, text }) => html`<p key=${id} class="told">${text}</p>`)}
  </details>`;
}

// --- The Mac

export function Mac() {
  const [asks, askFor] = useState(null);
  const [told, tell] = useState({});
  if (!state.news) return html`<main />`;
  const { mac, projects } = state.news;
  const act = async (name, act, done = "") => {
    tell({ [name]: "" });
    const { no } = await touch(act);
    tell({ [name]: no ?? done });
  };
  const note = (name) => told[name] && html`<p class="note" role="alert">${told[name]}</p>`;
  const games = projects.filter(({ play }) => play);
  return html`<main>
    <div class="list">
      <div class="row"><span class=${`light ${mac.memory}`} /><div><strong>${mac.says}</strong></div></div>
    </div>
    ${games.length > 0 && html`<h2>${say("play")}</h2>`}
    <div class="list">
      ${games.map(
        ({ id, name, play }) => html`<div class="row" key=${id}>
          <div><strong>${name}</strong><span>${told[`play${id}`] || play.says}</span></div>
          <button class="small" disabled=${play.running} onClick=${() => act(`play${id}`, { do: "play", project: id })}>
            ${say("play")}
          </button>
        </div>`,
      )}
    </div>
    <h2>${say("accounts")}</h2>
    <div class="list">
      ${mac.accounts.map((account) => html`<${Account} key=${account.brand + account.name} ...${account} />`)}
    </div>
    ${!mac.accounts.length &&
    html`<p class="text">${say("noAccount")}</p>
      <${Command}>powercrew account add claude<//>`}
    <h2>${say("notices")}</h2>
    <${Notices} />
    <h2>${say("devices")}</h2>
    <div class="list">
      ${mac.devices.map(
        (device) => html`<div class="row" key=${device.id}>
          <div>
            <strong>${device.name}</strong><span>${device.this ? say("this") : say("seen", ago(device.seen))}</span>
          </div>
          <button class="small" onClick=${() => askFor(device)}>${say("remove")}</button>
        </div>`,
      )}
    </div>
    ${note("device")}
    ${
      asks &&
      html`<${Sheet}
      title=${say("removeSure", asks.name)}
      text=${say("removeMore")}
      action=${say("remove")}
      danger
      onDone=${() => act("device", { do: "forget", device: asks.id })}
      onClose=${() => askFor(null)}
    />`
    }
  </main>`;
}

const BRANDS = { claude: "Claude", codex: "Codex" };

function Account({ name, brand, short, long, says }) {
  const bar = (label, used) => html`<div class="used">
    <span>${say(label)}</span>
    ${used !== null && html`<div class="bar"><i style=${{ width: `${Math.min(used, 100)}%` }} /></div>`}
    <span>${used === null ? say("unknown") : say("used", used)}</span>
  </div>`;
  return html`<div class="row">
    <div>
      <strong>${name === brand ? BRANDS[brand] : `${BRANDS[brand]} · ${name}`}</strong>
      <span class="select">${says}</span>
      ${bar("short", short)}${bar("long", long)}
    </div>
  </div>`;
}

function Notices() {
  const [told, tell] = useState("");
  if (!canNotify()) return html`<p class="text">${say(navigator.maxTouchPoints > 0 ? "homeMore" : "noNotices")}</p>`;
  if (Notification.permission === "denied") return html`<p class="text">${say("denied")}</p>`;
  const on = Notification.permission === "granted";
  const press = async () => {
    tell("");
    if (!on && !(await turnOnNotices())) return tell(say(Notification.permission === "denied" ? "denied" : "failed"));
    tell((await touch({ do: "test_notice" })).no ?? say("tested"));
  };
  return html`<div class="list"><button class="row link" onClick=${press}>${say(on ? "test" : "turnOn")}</button></div>
    ${told && html`<p class="note" role="alert">${told}</p>`}`;
}

// --- A new phone

export function Pair({ code }) {
  const [typed, type] = useState("");
  const [told, tell] = useState("");
  const [waits, wait] = useState(false);
  const connect = async (code) => {
    wait(true);
    const no = await pair(code);
    wait(false);
    tell(no ?? "");
  };
  // The camera brought the code along. Nothing is left to ask.
  useLayoutEffect(() => void (code && connect(code)), [code]);
  return html`<main class="pair">
    <img src="/icon.png" alt="" />
    <h1>${say("pair")}</h1>
    ${
      waits
        ? html`<p>${say("connecting")}</p>`
        : html`${told && html`<p class="note" role="alert">${told}</p>`}
          <p>${say("pairMore")}</p>
          <${Command}>powercrew phone<//>
          <input
            aria-label=${say("code")}
            placeholder=${say("code")}
            autocapitalize="characters"
            autocomplete="off"
            autocorrect="off"
            spellcheck=${false}
            value=${typed}
            onInput=${({ target }) => type(target.value)}
          />
          <button class="wide main" disabled=${!typed.trim()} onClick=${() => connect(typed.trim())}>
            ${say("connect")}
          </button>`
    }
  </main>`;
}
