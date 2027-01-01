// The pieces that more than one screen is made of.

import { h } from "./lib/preact.js";
import { useEffect, useLayoutEffect, useRef, useState } from "./lib/hooks.js";
import htm from "./lib/htm.js";
import { memory, outbox, state, tell } from "./link.js";
import { ago, clock, say } from "./words.js";

export const html = htm.bind(h);

const LINES = {
  talk: "M4 5.5h16v10.5H11l-4.5 3.5V16H4z",
  requests: "M9 6h11M9 12h11M9 18h11M4.5 6h.01M4.5 12h.01M4.5 18h.01",
  mac: "M4 5h16v11H4zM9 20h6",
  back: "M15 5l-7 7 7 7",
  open: "M9 5l7 7-7 7",
  add: "M12 5v14M5 12h14",
  send: "M12 19V5M6 11l6-6 6 6",
  close: "M6 6l12 12M18 6L6 18",
  good: "M5 12.5l4.5 4.5L19 7.5",
  bad: "M12 6v7M12 17.5h.01",
};

export const Icon = ({ name }) =>
  html`<svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d=${LINES[name]} /></svg>`;

// What is asked before something is given up or taken out.
export function Sheet({ title, text, action, danger, onDone, onClose }) {
  const dialog = useRef();
  useEffect(() => dialog.current.showModal(), []);
  const outside = (event) => event.target === dialog.current && onClose();
  return html`<dialog class="sheet" ref=${dialog} onClose=${onClose} onClick=${outside}>
    <div>
      <h2>${title}</h2>
      <p>${text}</p>
      <button class=${danger ? "wide danger" : "wide main"} onClick=${() => (onClose(), onDone())}>${action}</button>
      <button class="wide" onClick=${onClose}>${say("back")}</button>
    </div>
  </dialog>`;
}

// --- Pictures, films and texts

function Viewer({ file, onClose }) {
  const dialog = useRef();
  const [text, setText] = useState("");
  useEffect(() => {
    dialog.current.showModal();
    if (file.kind !== "text") return;
    fetch(`/file/${file.id}`)
      .then((answer) => answer.text())
      .then(setText, () => setText(say("noAnswer")));
  }, []);
  return html`<dialog class="viewer" ref=${dialog} onClose=${onClose}>
    <button class="round" aria-label=${say("close")} onClick=${onClose}><${Icon} name="close" /></button>
    ${file.kind === "text" ? html`<pre>${text}</pre>` : html`<img src=${`/file/${file.id}`} alt="" />`}
  </dialog>`;
}

export function File({ file, first }) {
  const [shown, show] = useState(false);
  const src = `/file/${file.id}`;
  if (file.kind === "mp4") {
    return html`<video class="film" src=${src} autoplay=${first} muted loop playsinline controls preload="metadata" />`;
  }
  const viewer = shown && html`<${Viewer} file=${file} onClose=${() => show(false)} />`;
  if (file.kind === "text")
    return html`<button class="link" onClick=${() => show(true)}>${say("text")}</button>${viewer}`;
  return html`<button class=${first ? "film" : "thumb"} aria-label=${say("show")} onClick=${() => show(true)}>
      <img src=${src} alt="" loading="lazy" /></button
    >${viewer}`;
}

// A picture that is still on the phone, drawn by hand: the page may not show anything that the Mac did not send.
function Picture({ bytes }) {
  const canvas = useRef();
  useEffect(() => {
    createImageBitmap(new Blob([bytes])).then((picture) => {
      if (!canvas.current) return;
      Object.assign(canvas.current, { width: picture.width, height: picture.height });
      canvas.current.getContext("2d").drawImage(picture, 0, 0);
    });
  }, [bytes]);
  return html`<canvas class="thumb" ref=${canvas} />`;
}

// Smaller, and without the place where it was taken.
const LARGEST = 2000;
async function shrink(file) {
  const picture = await createImageBitmap(file);
  const scale = Math.min(1, LARGEST / Math.max(picture.width, picture.height));
  const canvas = document.createElement("canvas");
  Object.assign(canvas, { width: Math.round(picture.width * scale), height: Math.round(picture.height * scale) });
  const brush = canvas.getContext("2d");
  brush.fillStyle = "#fff";
  brush.fillRect(0, 0, canvas.width, canvas.height);
  brush.drawImage(picture, 0, 0, canvas.width, canvas.height);
  const small = await new Promise((done) => canvas.toBlob(done, "image/jpeg", 0.85));
  return small.arrayBuffer();
}

// --- The conversation

const HOUR = 3600;

export function Words({ id }) {
  const view = state.requests[id];
  const words = (view?.words ?? []).filter(({ who }) => who !== "service");
  const mine = outbox.items.filter(
    ({ once, act, request }) =>
      act.do === "say" && (request ?? act.request) === id && !words.some((word) => word.once === once),
  );
  // Only below the last one that it is true for, like the messages of the phone.
  const became = new Map();
  for (const word of words) {
    if (word.who === "owner") became.set(word.id <= (view.read ?? 0) ? "read" : "received", word);
  }
  const label = (word) => ["read", "received"].filter((name) => became.get(name) === word).map((name) => say(name))[0];
  return html`<div class="words">
    ${words.map(
      (word, place) => html`
        ${(place === 0 || word.at - words[place - 1].at > HOUR) &&
        html`<time key=${`at${word.id}`}>${clock(word.at)}</time>`}
        <${Bubble} key=${word.once} who=${word.who} text=${word.text} below=${label(word)}>
          ${word.files.map((file) => html`<${File} key=${file.id} file=${file} />`)}
        <//>
      `,
    )}
    ${mine.map((item) => html`<${Waiting} key=${item.once} item=${item} />`)}
  </div>`;
}

const Bubble = ({ who, text, below, children }) => html`<div class=${`bubble ${who}`}>
  ${children}${text && html`<p>${text}</p>`}${below && html`<small>${below}</small>`}
</div>`;

function Waiting({ item }) {
  const line = useRef();
  const below = item.no ?? say(item.got ? "received" : item.loose ? "loose" : "kept");
  useEffect(() => line.current.scrollIntoView({ block: "nearest" }), [below]);
  return html`<div class="waiting" ref=${line}>
    <${Bubble} who="owner" text=${item.act.text} below=${below}>
      ${item.pictures.map(({ bytes }, place) => html`<${Picture} key=${place} bytes=${bytes} />`)}
    <//>
    ${
      item.no &&
      html`<div class="choices">
      <button onClick=${() => outbox.forget([item.once])}>${say("away")}</button>
      <button onClick=${() => outbox.again(item)}>${say("again")}</button>
    </div>`
    }
  </div>`;
}

// Where the owner speaks. `busy`: an agent is at work, and can be interrupted.
export function Field({ request, hint, busy }) {
  const draft = `draft:${request}`;
  const [text, setText] = useState(() => memory.get(draft) ?? "");
  const [pictures, setPictures] = useState([]);
  const [trouble, setTrouble] = useState("");
  const area = useRef();
  useLayoutEffect(() => {
    area.current.style.height = "auto";
    area.current.style.height = `${area.current.scrollHeight}px`;
  }, [text]);

  const write = (words) => {
    setText(words);
    memory.set(draft, words);
  };
  const add = async (event) => {
    const files = [...event.target.files];
    event.target.value = "";
    setTrouble("");
    for (const file of files) {
      const bytes = await shrink(file).catch(() => setTrouble(say("noPicture")));
      if (bytes) setPictures((all) => [...all, bytes]);
    }
  };
  const ready = text.trim() || pictures.length > 0;
  const send = (now) => {
    if (!ready) return;
    const telling = tell({ do: "say", request, text: text.trim(), files: [], now }, pictures);
    setText("");
    setPictures([]);
    // Only now is it forgotten here: the message is written down before anything else happens.
    telling.finally(() => memory.get(draft) === text && memory.set(draft, ""));
  };
  const key = (event) => {
    const enter = event.key === "Enter" && !event.shiftKey && !event.isComposing;
    if (!enter || !matchMedia("(pointer: fine)").matches) return;
    event.preventDefault();
    send(false);
  };
  return html`<div class="field">
    ${trouble && html`<p class="note">${trouble}</p>`}
    ${
      pictures.length > 0 &&
      html`<div class="pictures">
      ${pictures.map(
        (bytes) => html`<button
          key=${bytes}
          aria-label=${say("remove")}
          onClick=${() => setPictures((all) => all.filter((one) => one !== bytes))}
        >
          <${Picture} bytes=${bytes} /><span><${Icon} name="close" /></span>
        </button>`,
      )}
    </div>`
    }
    ${busy &&
    ready &&
    html`<div class="note">
      ${say("later")}<button class="link" onClick=${() => send(true)}>${say("sendNow")}</button>
    </div>`}
    <div class="line">
      <label class="round" aria-label=${say("picture")}>
        <input type="file" accept="image/jpeg,image/png" multiple onChange=${add} /><${Icon} name="add" />
      </label>
      <textarea
        ref=${area}
        rows="1"
        aria-label=${hint}
        placeholder=${hint}
        value=${text}
        onInput=${(event) => write(event.target.value)}
        onKeyDown=${key}
      />
      <button class="round send" aria-label=${say("send")} disabled=${!ready} onClick=${() => send(false)}>
        <${Icon} name="send" />
      </button>
    </div>
  </div>`;
}

// --- What only the owner can decide

export function Card({ card, title, request }) {
  const answer = outbox.items.find(({ act }) => act.do === "answer" && act.card === card.id);
  const choose = async (option) => {
    if (answer) await outbox.forget([answer.once]);
    tell({ do: "answer", card: card.id, option });
  };
  const below = answer && (answer.no ?? say(answer.got ? "thanks" : answer.loose ? "loose" : "kept"));
  return html`<section class="card">
    ${title && html`<a class="title" href=${`#/r/${request}`}>${title}<${Icon} name="open" /></a>`}
    <p>${card.text}</p>
    ${card.options.map(
      (option, place) => html`<button
        class=${`wide ${(answer ? answer.act.option : card.best) === place ? "main" : ""}`}
        disabled=${answer && !answer.no}
        onClick=${() => choose(place)}
      >
        ${option}
      </button>`,
    )}
    ${below && html`<small>${below}</small>`}
  </section>`;
}

export const since = (at) => html`<time>${ago(at)}</time>`;
