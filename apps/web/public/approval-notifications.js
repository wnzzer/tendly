// Notification actions use the same authenticated endpoint as the visible panel.
self.addEventListener("notificationclick", event => {
  const { path, requestId, href } = event.notification.data;
  event.notification.close();
  event.waitUntil(
    (async () => {
      if (event.action === "accept" || event.action === "decline") {
        try {
          const response = await fetch(path, {
            method: "POST",
            headers: { "Content-Type": "application/json", "X-Tendly-Client": "web" },
            body: JSON.stringify({ request_id: requestId, decision: event.action }),
          });
          if (response.ok) return;
        } catch {
          // Open the panel if the browser could not deliver the decision.
        }
      }
      const url = new URL(href, self.location.origin).href;
      const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      const existing = windows.find(client => client.url === url);
      if (existing) await existing.focus();
      else await self.clients.openWindow(url);
    })(),
  );
});
