// Web push (flag `web_push`): the browser's permission, asked only after the app's own explanation
// step, and the subscription the instance sends to. The states are the browser's.
import { command, query } from './api'
import { flag } from './app.svelte'

export type PushStand = 'aus' | 'nicht_unterstuetzt' | 'offen' | 'erlaubt' | 'abgelehnt'

export function pushStand(): PushStand {
  if (!flag('web_push')) return 'aus'
  if (!('serviceWorker' in navigator) || !('PushManager' in window) || !('Notification' in window)) return 'nicht_unterstuetzt'
  return Notification.permission === 'granted' ? 'erlaubt' : Notification.permission === 'denied' ? 'abgelehnt' : 'offen'
}

const b64 = (buf: ArrayBuffer | null) => btoa(String.fromCharCode(...new Uint8Array(buf ?? new ArrayBuffer(0)))).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
const roh = (s: string) => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/')), (c) => c.charCodeAt(0))

/** Asks the browser, then subscribes this device; returns the state afterwards. */
export async function erlauben(): Promise<PushStand> {
  if ((await Notification.requestPermission()) !== 'granted') return pushStand()
  const reg = await navigator.serviceWorker.register('/sw.js')
  const { vapid_public_key } = await query('push.schluessel', {})
  const abo = (await reg.pushManager.getSubscription()) ?? (await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: roh(vapid_public_key) }))
  await command('push.abonnieren', { endpoint: abo.endpoint, p256dh: b64(abo.getKey('p256dh')), auth: b64(abo.getKey('auth')) })
  return pushStand()
}
