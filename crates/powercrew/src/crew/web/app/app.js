// The frame around the screens: the title, the line that says what is wrong, and the bar at the bottom.

import { render } from "./lib/preact.js";
import { drawWith, needing, start, state } from "./link.js";
import { html, Icon } from "./parts.js";
import { Mac, Pair, Projects, Request, Requests, Talk } from "./screens.js";
import { ago, say } from "./words.js";

const SCREENS = { talk: Talk, requests: Requests, mac: Mac };

// The first thing that is true, and nothing when all is well.
function trouble() {
  const now = Date.now() / 1000;
  if (!navigator.onLine) return say("offline");
  if (!state.asked || (!state.failed && now - state.asked < 1)) return null;
  if (!state.failed || now - state.seen < 60) return say("looking");
  return say("silent", state.seen ? say("seen", ago(state.seen)) : "");
}

function App() {
  const [name = "talk", id] = state.route;
  const code = name === "pair" ? id : null;
  if (code || !state.paired) return html`<${Pair} code=${code} />`;
  const wrong = trouble();
  const Screen = SCREENS[name] ?? Talk;
  return html`<div class=${wrong ? "app old" : "app"}>
    ${
      name === "r"
        ? html`<header class="small">
            <a class="back" href=${`#/${state.tab}`}><${Icon} name="back" />${say(state.tab || "talk")}</a>
          </header>`
        : html`<header>
            <h1>${say(SCREENS[name] ? name : "talk")}</h1>
            ${Screen === Talk && html`<${Projects} />`}
          </header>`
    }
    ${wrong && html`<p class="wrong" role="status">${wrong}</p>`}
    ${name === "r" ? html`<${Request} key=${id} id=${Number(id)} />` : html`<${Screen} /><${Tabs} now=${Screen} />`}
  </div>`;
}

function Tabs({ now }) {
  const count = needing().length;
  const tab = (name) => html`<a
    href=${name === "talk" ? "#/" : `#/${name}`}
    aria-current=${SCREENS[name] === now ? "page" : null}
    onClick=${(event) => {
      event.preventDefault();
      location.replace(event.currentTarget.href);
    }}
  >
    <${Icon} name=${name} />${say(name)}${name === "requests" && count > 0 && html`<b>${count}</b>`}
  </a>`;
  return html`<nav>${Object.keys(SCREENS).map(tab)}</nav>`;
}

const draw = () => render(html`<${App} />`, document.body);

// The keyboard of an iPhone covers the page and does not make it smaller, so the page does that itself.
function fit() {
  const { height } = window.visualViewport;
  document.documentElement.style.setProperty("--height", `${height}px`);
  document.documentElement.classList.toggle("typing", window.innerHeight - height > 120);
  window.scrollTo(0, 0);
  draw();
}

window.visualViewport?.addEventListener("resize", fit);
drawWith(draw);
start();
