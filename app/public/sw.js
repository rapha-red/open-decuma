// Web push of the instance: shows the notification ({text, link}) and opens its link on a tap.
self.addEventListener('push', (e) => {
  const d = e.data ? e.data.json() : {}
  e.waitUntil(self.registration.showNotification('Decuma', { body: d.text || '', icon: '/icon-192.png', data: { link: d.link || '' } }))
})
self.addEventListener('notificationclick', (e) => {
  e.notification.close()
  e.waitUntil(self.clients.openWindow('/' + (e.notification.data.link || '#/benachrichtigungen')))
})
