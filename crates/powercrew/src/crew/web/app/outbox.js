// What the owner said and the Mac does not have yet. It is written down on the phone before it is sent, and crossed out
// only when the Mac says that it has it. Each thing has an id of its own, so that sending it twice does no harm.
//
// An item is { once, order, at, act, pictures: [{ bytes, id }] }, and while the page is open also
//   loose  the phone could not write it down
//   got    the Mac has it, and it is only here until the page shows what the Mac knows
//   no     the Mac does not take it, and this is why. The owner can send it again or throw it away

export class Outbox {
  // `shelf` is the storage: all, put and remove. `upload` and `act` ask the Mac for { status, body }, and throw without
  // an answer. `changed` is called after each change, with the item that has just arrived, if it is that.
  constructor({ shelf, upload, act, changed }) {
    Object.assign(this, { shelf, upload, act, changed, items: [], sending: null });
  }

  async open() {
    const kept = (await this.shelf.all()).filter((item) => !this.items.some(({ once }) => once === item.once));
    this.items = [...kept.sort((a, b) => a.order - b.order), ...this.items];
    this.changed();
  }

  waiting() {
    return this.items.filter((item) => !item.got && !item.no);
  }

  // Comes back when it is written down. Sending can take longer.
  async add(act, pictures = []) {
    await this.write(act, pictures);
    this.push();
  }

  async write(act, pictures) {
    const order = this.items.reduce((last, item) => Math.max(last, item.order), 0) + 1;
    const at = Math.floor(Date.now() / 1000);
    const item = { once: act.once, order, at, act, pictures: pictures.map((bytes) => ({ bytes })) };
    this.items.push(item);
    this.changed();
    await this.keep(item);
    this.changed();
  }

  async keep(item) {
    const { once, order, at, act, pictures, no } = item;
    item.loose = await this.shelf.put({ once, order, at, act, pictures, no }).then(
      () => false,
      () => true,
    );
  }

  // Sends everything in its order, and stops at the first that gets no answer. The next call goes on there.
  push() {
    const all = async () => {
      for (let item; (item = this.waiting()[0]);) await this.deliver(item);
    };
    // Without an answer nothing is lost.
    this.sending ??= all()
      .catch(() => {})
      .finally(() => (this.sending = null));
    return this.sending;
  }

  async deliver(item) {
    for (const picture of item.pictures) {
      if (picture.id) continue;
      const { status, body } = await this.upload(picture.bytes);
      if (status !== 200) return this.refuse(item, status, body);
      picture.id = body.id;
      await this.keep(item);
    }
    const files = item.pictures.map((picture) => picture.id);
    const { status, body } = await this.act(files.length ? { ...item.act, files } : item.act);
    if (status !== 200) return this.refuse(item, status, body);
    await this.shelf.remove(item.once).catch(() => {});
    item.got = true;
    item.request = body.request;
    this.changed(item);
  }

  async refuse(item, status, body) {
    if (!body.no || status === 401 || status === 408 || status === 429 || status >= 500) throw new Error(`${status}`);
    item.no = body.no;
    await this.keep(item);
    this.changed();
  }

  // The owner wants it sent after all. That is a new touch, and its pictures may be gone from the Mac.
  async again(item) {
    const act = { ...item.act, once: crypto.randomUUID() };
    await this.write(
      act,
      item.pictures.map((picture) => picture.bytes),
    );
    await this.forget([item.once]);
    this.push();
  }

  // The page shows these from the news now, or the owner threw them away.
  async forget(onces) {
    const gone = this.items.filter((item) => onces.includes(item.once));
    if (!gone.length) return;
    this.items = this.items.filter((item) => !gone.includes(item));
    for (const item of gone) await this.shelf.remove(item.once).catch(() => {});
    this.changed();
  }
}
