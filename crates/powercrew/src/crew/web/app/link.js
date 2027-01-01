// The line to the Mac: the news that come in, and the touches that go out. The page only shows what is in `state`.

import { Outbox } from "./outbox.js";
import { say, speak } from "./words.js";

export const state = {
  route: [], // the address behind "#/", such as ["r", "12"]
  news: null, // the last that came, also from the last time the page was open
  tab: "requests", // where the way back from a request leads. Empty: Talk
  requests: {}, // each request that was opened, with all of its words
  seen: 0, // when the Mac last answered, in seconds
  asked: 0, // since when an answer that should come at once has not come. 0: the line is fine
  failed: false,
  paired: true,
};

let draw = () => {};
export const drawWith = (how) => (draw = how);

const now = () => Date.now() / 1000;
const sleep = (seconds) => new Promise((done) => setTimeout(done, seconds * 1000));

// Small things that may be missing without harm. The storage can be full or closed.
export const memory = {
  get: (name) => {
    try {
      return JSON.parse(localStorage.getItem(name));
    } catch {
      return null;
    }
  },
  set: (name, value) => {
    try {
      if (value) localStorage.setItem(name, JSON.stringify(value));
      else localStorage.removeItem(name);
    } catch {
      // It stays on the screen.
    }
  },
};

// Throws when nobody answered, or something between us and the Mac did.
async function ask(path, seconds, options = {}) {
  const signals = [AbortSignal.timeout(seconds * 1000), options.signal].filter(Boolean);
  const answer = await fetch(path, { cache: "no-store", ...options, signal: AbortSignal.any(signals) });
  const body = await answer.json();
  if (answer.status === 401 && state.paired) {
    // Somebody took this phone off the list. It keeps nothing but what the owner still wants to say.
    Object.assign(state, { paired: false, news: null, requests: {} });
    save();
    draw();
  }
  return { status: answer.status, body };
}

const post = (path, body) =>
  ask(path, 20, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });

// --- What goes out

// A new connection each time: the one of an iPhone can be lost while the app sleeps, and then it says nothing any more.
async function shelf(mode, work) {
  const opening = new Promise((done, failed) => {
    const asking = indexedDB.open("powercrew", 1);
    asking.onupgradeneeded = () => asking.result.createObjectStore("outbox", { keyPath: "once" });
    asking.onsuccess = () => done(asking.result);
    asking.onerror = () => failed(asking.error);
    setTimeout(() => failed(new Error("the storage does not answer")), 3000);
  });
  const base = await opening;
  try {
    const writing = base.transaction("outbox", mode, { durability: "strict" });
    const asking = work(writing.objectStore("outbox"));
    await new Promise((done, failed) => {
      writing.oncomplete = done;
      writing.onabort = () => failed(writing.error);
    });
    return asking.result;
  } finally {
    base.close();
  }
}

export const outbox = new Outbox({
  shelf: {
    all: () => shelf("readonly", (items) => items.getAll()),
    put: (item) => shelf("readwrite", (items) => items.put(item)),
    remove: (once) => shelf("readwrite", (items) => items.delete(once)),
  },
  upload: (bytes) => ask("/api/file", 120, { method: "POST", headers: { "Content-Type": "image/jpeg" }, body: bytes }),
  act: (act) => post("/api/do", act),
  changed: (item) => {
    // Words for a request that is over begin a new one. The owner goes there, if the old one is still in front.
    if (item?.request && state.route[0] === "r" && Number(state.route[1]) === item.act.request) open(item.request);
    draw();
  },
});

export const open = (request) => location.replace(`#/r/${request}`);

// Words and answers are never lost: they wait on the phone for as long as it takes.
export const tell = (act, pictures) => outbox.add({ once: crypto.randomUUID(), ...act }, pictures);

// Any other touch counts now or not at all. Gives { request } when it was done, or { no } with the reason.
export async function touch(act) {
  const once = crypto.randomUUID();
  for (const wait of [0, 1, 3]) {
    await sleep(wait);
    try {
      const { status, body } = await post("/api/do", { ...act, once });
      if (status < 500) return body;
    } catch {
      // The same touch again does no harm.
    }
  }
  return { no: say("noAnswer") };
}

export async function pair(code) {
  const machine = navigator.userAgent.match(/iPhone|iPad|Android|Macintosh/)?.[0] ?? "Browser";
  try {
    const { status, body } = await post("/api/pair", { code, name: machine.replace("Macintosh", "Mac") });
    if (status !== 200) return body.no;
  } catch {
    return say("noAnswer");
  }
  state.paired = true;
  location.replace("#/");
  listenAgain();
}

// --- What comes in

let turn = new AbortController();
let since = null;

// Drops the question that is open and asks for everything at once: after sleep, nobody knows whether the old one lives.
export function listenAgain() {
  since = null;
  if (!state.failed) state.asked = 0;
  turn.abort();
}

// The request whose words the page shows.
export function opened() {
  if (state.route[0] === "r") return Number(state.route[1]);
  return state.route.length ? null : (project()?.chat ?? null);
}

export function choose(id) {
  memory.set("project", id);
  listenAgain();
  draw();
}

// The project of the conversation.
export function project() {
  const all = state.news?.projects ?? [];
  return all.find(({ id }) => id === memory.get("project")) ?? all[0];
}

async function listen() {
  let last;
  for (let wait = 0; ;) {
    turn = new AbortController();
    const { signal } = turn;
    const woken = new Promise((done) => signal.addEventListener("abort", done));
    // A phone that is not looked at must not ask, because the Mac then thinks that the owner saw it.
    if (document.hidden || !state.paired) {
      await woken;
      continue;
    }
    const request = opened();
    if (request !== last) since = null;
    last = request;
    if (since === null) {
      state.asked ||= now();
      setTimeout(draw, 1100);
    }
    try {
      const { status, body } = await ask(`/api/news?${address(request)}`, since === null ? 15 : 40, { signal });
      if (signal.aborted || status === 401) continue;
      if (status !== 200) throw new Error(`${status}`);
      hear(body, request);
      wait = 0;
    } catch {
      if (signal.aborted) continue;
      state.failed = true;
      state.asked ||= now();
      since = null;
      draw();
      wait = Math.min(wait * 2 || 1, 15);
      await Promise.race([sleep(wait), woken]);
    }
  }
}

function address(request) {
  const words = state.requests[request]?.words ?? [];
  const has = { since, request, after: words.at(-1)?.id };
  return new URLSearchParams(Object.entries(has).filter(([, value]) => value != null));
}

function hear(news, request) {
  const { request: view, ...rest } = news;
  since = news.now;
  Object.assign(state, { news: rest, seen: now(), asked: 0, failed: false });
  if (view) {
    const had = state.requests[view.id]?.words ?? [];
    const fresh = view.words.filter(({ id }) => id > (had.at(-1)?.id ?? 0));
    state.requests[view.id] = { ...view, words: [...had, ...fresh] };
  } else if (request) {
    state.requests[request] = null;
  }
  const words = view?.words.map(({ once }) => once) ?? [];
  const cards = news.requests.map(({ card }) => card?.id);
  const answers = outbox.items.filter(
    ({ got, no, act }) => (got || no) && act.do === "answer" && !cards.includes(act.card),
  );
  outbox.forget([...words, ...answers.map(({ once }) => once)]);
  outbox.push();
  if (now() - saved > 10) save();
  speak(news.app.lang);
  navigator.setAppBadge?.(needing().length).catch(() => {});
  renew(news.app.version);
  bringSubscription();
  draw();
}

// For the next time that the page opens without a connection. It is written whole, so not with every change.
let saved = 0;
function save() {
  saved = now();
  const { news, requests, seen } = state;
  memory.set("last", { version: self.version, news, requests, seen });
}

// The requests that need the owner, as the Mac says.
export const needing = () => state.news?.requests.filter(({ group }) => group === "needs_you") ?? [];

// --- The page and the notices

// The browser looks for a newer page and keeps it. Then this one makes room, as soon as nobody is writing.
let looked = self.version;
function renew(version) {
  if (looked !== version) {
    looked = version;
    navigator.serviceWorker
      ?.getRegistration()
      .then((old) => old?.update())
      .catch(() => {});
  }
  if (
    renew.ready &&
    !document.activeElement?.matches("textarea, input") &&
    !document.querySelector("dialog, .pictures")
  ) {
    location.reload();
  }
}

export const canNotify = () => "Notification" in window && Boolean(window.pushManager || "PushManager" in window);

// The phone can lose its subscription by itself, so the Mac gets it again each time that the page opens.
let brought = null;
async function bringSubscription() {
  const { key } = state.news.app;
  if (!canNotify() || Notification.permission !== "granted" || brought === key) return false;
  brought = key;
  try {
    const manager = window.pushManager ?? (await navigator.serviceWorker.ready).pushManager;
    let subscription = await manager.getSubscription();
    if (subscription && memory.get("key") !== key) {
      await subscription.unsubscribe();
      subscription = null;
    }
    subscription ??= await manager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
    memory.set("key", key);
    return (await post("/api/push", subscription)).status === 200;
  } catch {
    return false;
  }
}

// Has to be called by a touch, or the phone does not ask the owner. Says whether notices are on.
export async function turnOnNotices() {
  if ((await Notification.requestPermission()) !== "granted") return false;
  brought = null;
  return bringSubscription();
}

export function start() {
  const last = memory.get("last");
  // What another version wrote may have another form.
  if (last?.version === self.version) {
    Object.assign(state, { news: last.news, requests: last.requests, seen: last.seen });
  }
  speak(state.news?.app.lang ?? navigator.language);
  const go = () => {
    state.route = location.hash.split("/").slice(1).filter(Boolean);
    if (state.route[0] !== "r") state.tab = state.route[0] ?? "";
    listenAgain();
    draw();
  };
  window.addEventListener("hashchange", go);
  for (const event of ["online", "offline", "pageshow"]) window.addEventListener(event, () => (listenAgain(), draw()));
  window.addEventListener("pagehide", save);
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) save();
    state.failed = false;
    brought = null;
    listenAgain();
  });
  // The times on the screen grow old, and what waits is tried again.
  setInterval(() => {
    if (state.asked && outbox.waiting().length) outbox.push();
    if (!document.hidden) draw();
  }, 5000);
  let had = navigator.serviceWorker?.controller;
  navigator.serviceWorker?.addEventListener("controllerchange", () => {
    renew.ready = Boolean(had);
    had = true;
  });
  navigator.serviceWorker?.register("/sw.js").catch(() => {});
  go();
  listen();
  outbox.open().then(
    () => outbox.push(),
    () => {},
  );
}
