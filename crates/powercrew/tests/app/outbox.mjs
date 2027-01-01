// What the owner says reaches the Mac once and in order, wherever the phone is stopped. `cargo test` runs this in node.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const source = readFileSync(new URL("../../src/crew/web/app/outbox.js", import.meta.url), "utf8");
const { Outbox } = await import(`data:text/javascript,${encodeURIComponent(source)}`);

const settled = async () => {
  for (let turn = 0; turn < 40; turn += 1) await new Promise(setImmediate);
};
const say = (once, text) => ({ do: "say", once, request: 12, text, files: [], now: false });

// A Mac and a storage that go on when the page is gone. `trouble(name)` is called before and after each thing they do.
function world(trouble = () => {}) {
  const kept = new Map();
  const mac = { said: [], pictures: [], sent: 0 };
  const at = (name, work) => async (value) => {
    await trouble(`before ${name}`);
    const answer = work(value);
    await trouble(`after ${name}`);
    return answer;
  };
  const parts = {
    shelf: {
      all: at("all", () => structuredClone([...kept.values()])),
      put: at("put", (item) => void kept.set(item.once, structuredClone(item))),
      remove: at("remove", (once) => void kept.delete(once)),
    },
    upload: at("upload", (bytes) => ({ status: 200, body: { id: `f_${mac.pictures.push(bytes) - 1}` } })),
    act: at("act", (act) => {
      mac.sent += 1;
      if (!mac.said.some(({ once }) => once === act.once)) mac.said.push(act);
      return { status: 200, body: { ok: true, request: null } };
    }),
    changed: () => {},
  };
  return { kept, mac, parts };
}

test("a phone that is stopped at any moment loses nothing and says nothing twice", async () => {
  let stops = 0;
  for (let stop = 1; ; stop += 1) {
    let moments = 0;
    let canStop = true;
    const { kept, mac, parts } = world(() => (canStop && (moments += 1) >= stop ? new Promise(() => {}) : undefined));
    const names = () => mac.said.map(({ once }) => once);
    const first = new Outbox(parts);
    // From here on the field is empty, so nobody else has the words.
    const promised = [];
    const both = [new Uint8Array([1]), new Uint8Array([2])];
    first.add(say("a", "The boats should float both ways"), both).then(() => promised.push("a"));
    await settled();
    first.add(say("b", "Also the small one")).then(() => promised.push("b"));
    await settled();
    if (moments < stop) break;
    stops += 1;
    canStop = false;
    const wrote = new Set([...kept.keys(), ...names()]);
    assert.ok(
      promised.every((once) => wrote.has(once)),
      `stopped at ${stop}, ${promised} was promised`,
    );

    const second = new Outbox(parts);
    await second.open();
    await second.push();
    await settled();
    assert.deepEqual(
      names(),
      ["a", "b"].filter((once) => wrote.has(once)),
      `stopped at ${stop}`,
    );
    const pictures = mac.said.find(({ once }) => once === "a")?.files.map((id) => mac.pictures[Number(id.slice(2))][0]);
    if (wrote.has("a")) assert.deepEqual(pictures, [1, 2], `stopped at ${stop}`);
    assert.equal(kept.size, 0, "and the phone forgets what has arrived");
  }
  assert.ok(stops > 15, `${stops} moments were tried`);
});

test("without a connection it waits, and then goes once", async () => {
  let away = true;
  const { kept, mac, parts } = world((moment) => {
    if (away && moment === "before act") throw new TypeError("no network");
  });
  const outbox = new Outbox(parts);
  await outbox.add(say("a", "The boats should float both ways"));
  await outbox.push();
  assert.deepEqual([mac.said.length, kept.size, outbox.waiting().length], [0, 1, 1]);
  away = false;
  await Promise.all([outbox.push(), outbox.push(), outbox.push()]);
  assert.deepEqual([mac.sent, kept.size, outbox.items[0].got], [1, 0, true]);
});

test("when only the answer is lost, the same id goes again", async () => {
  let lost = 1;
  const { mac, parts } = world((moment) => {
    if (moment === "after act" && lost-- > 0) throw new TypeError("no network");
  });
  const outbox = new Outbox(parts);
  await outbox.add(say("a", "The boats should float both ways"));
  await settled();
  await outbox.push();
  assert.deepEqual([mac.sent, mac.said.length], [2, 1]);
});

test("a refusal is shown, holds nobody up, and can be sent again or thrown away", async () => {
  const { kept, mac, parts } = world();
  const { act } = parts;
  let status = 413;
  parts.act = (one) => (one.text === "long" && status ? { status, body: { no: "This is too much." } } : act(one));
  const outbox = new Outbox(parts);
  await outbox.add(say("a", "long"), [new Uint8Array([1])]);
  await outbox.add(say("b", "short"));
  await settled();
  assert.deepEqual([outbox.items[0].no, mac.said.map(({ once }) => once).join()], ["This is too much.", "b"]);
  const later = new Outbox(parts);
  await later.open();
  assert.equal(later.items[0].no, "This is too much.", "also after the page was closed");
  status = 0;
  await outbox.again(outbox.items[0]);
  await settled();
  assert.deepEqual([mac.said[1].text, mac.pictures.length, kept.size], ["long", 2, 0]);
  assert.notEqual(mac.said[1].once, "a", "or the Mac would give the same answer again");

  status = 401;
  await outbox.add(say("c", "long"));
  await settled();
  assert.deepEqual([kept.size, outbox.waiting().length], [1, 1], "a phone without a pairing keeps it");
  await outbox.forget(["c"]);
  assert.equal(kept.size, 0);
});

test("a phone that cannot write it down says so and sends it all the same", async () => {
  const { mac, parts } = world((moment) => {
    if (moment === "before put" || moment === "before act") throw new Error("full");
  });
  const outbox = new Outbox(parts);
  await outbox.add(say("a", "The boats should float both ways"));
  assert.equal(outbox.items[0].loose, true);
  await settled();
  outbox.act = async (act) => ({ status: 200, body: { ok: mac.said.push(act), request: null } });
  await outbox.push();
  assert.equal(mac.said.length, 1);
});
