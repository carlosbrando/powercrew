// Keeps the page on the phone, so that it opens at once and without a connection. The file with the version is part of
// this one: when it changes, the browser installs this again, with everything that belongs to it.
importScripts("/version.js");

const FILES = [
  "/",
  "/app.css",
  "/app.js",
  "/icon.png",
  "/lib/hooks.js",
  "/lib/htm.js",
  "/lib/preact.js",
  "/link.js",
  "/manifest.json",
  "/outbox.js",
  "/parts.js",
  "/screens.js",
  "/version.js",
  "/words.js",
];

self.addEventListener("install", (event) => {
  const files = FILES.map((file) => new Request(file, { cache: "reload" }));
  event.waitUntil(caches.open(self.version).then((cache) => cache.addAll(files)));
  self.skipWaiting();
});

self.addEventListener("activate", (event) => {
  const old = async () => {
    for (const name of await caches.keys()) if (name !== self.version) await caches.delete(name);
    await self.clients.claim();
  };
  event.waitUntil(old());
});

// Only the page itself. News, pictures and films go straight to the Mac.
self.addEventListener("fetch", (event) => {
  const { origin, pathname } = new URL(event.request.url);
  if (event.request.method !== "GET" || origin !== location.origin || !FILES.includes(pathname)) return;
  event.respondWith(caches.match(pathname).then((kept) => kept ?? fetch(event.request)));
});

// An iPhone shows notices by itself. This is for the browsers that do not.
self.addEventListener("push", (event) => {
  const { title, body, lang, navigate } = event.data.json().notification;
  event.waitUntil(self.registration.showNotification(title, { body, lang, icon: "/icon.png", data: navigate }));
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(self.clients.openWindow(event.notification.data));
});
