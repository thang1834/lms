import { defineStore } from 'pinia';
import {
  notificationWsUrl,
  type AppNotification,
  type NotificationRealtimeEvent,
  type NotificationWsTicket,
} from '@lms/api-client';

/**
 * Real-time in-app notifications (feature 98): one WebSocket
 * per signed-in tab pushing new inbox rows and read-state
 * sync, with the unread badge as the visible surface.
 *
 * Connection flow: mint a single-use ticket over REST (the
 * access token never travels in a URL), open the socket,
 * resynchronize the badge from the `connected` frame, then
 * apply `notification.created`/`read`/`read_all` frames.
 * Any disconnect (network, server restart, the server's
 * 30-minute connection cap, eviction past the per-session
 * limit) reconnects with exponential backoff and a fresh
 * ticket; while the socket is down a 60-second REST poll of
 * the unread count keeps the badge honest, so real-time is
 * an accelerator over the inbox, never its replacement.
 *
 * A center-less `PLATFORM_ADMIN` operator holds
 * `notifications:read` for its platform inbox (migration
 * 0067, backup overdue alerts), so it connects and polls
 * exactly like a tenant account; other center-less
 * accounts hold no inbox and never connect.
 */
const POLL_INTERVAL_MS = 60_000;
const MAX_RECONNECT_DELAY_MS = 30_000;
const TENANT_ROLES = [
  'SUPER_ADMIN',
  'ACADEMIC_MANAGER',
  'CLASS_COORDINATOR',
  'TEACHER',
  'TA',
  'EXAMINER',
  'STUDENT',
  'PARENT',
];

interface NotificationsState {
  unreadCount: number;
  connected: boolean;
  /** Bumped on every pushed change; the inbox page reloads on it. */
  revision: number;
  lastCreated: AppNotification | null;
}

// Socket and timers live outside Pinia state: they are not
// reactive data and must not be serialized or proxied.
let socket: WebSocket | null = null;
let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
let pollTimer: ReturnType<typeof setInterval> | null = null;
let heartbeatTimer: ReturnType<typeof setInterval> | null = null;
let reconnectAttempt = 0;
let generation = 0;
let started = false;

export const useNotificationsStore = defineStore('notifications', {
  state: (): NotificationsState => ({
    unreadCount: 0,
    connected: false,
    revision: 0,
    lastCreated: null,
  }),
  actions: {
    eligible(): boolean {
      const auth = useAuthStore();
      if (!auth.isSignedIn) return false;
      // Tenant account: own center inbox. Center-less
      // platform operator: platform inbox (backup alerts).
      if (auth.user?.centerId != null) {
        return auth.roles.some((role) => TENANT_ROLES.includes(role));
      }
      return auth.roles.includes('PLATFORM_ADMIN');
    },

    /** Starts (or restarts) the socket + polling fallback. */
    start() {
      if (!import.meta.client || started || !this.eligible()) return;
      started = true;
      generation += 1;
      reconnectAttempt = 0;
      void this.refreshUnreadCount();
      void this.connect(generation);
      pollTimer = setInterval(() => {
        if (!this.connected) void this.refreshUnreadCount();
      }, POLL_INTERVAL_MS);
    },

    /** Stops everything and clears the badge (sign-out). */
    stop() {
      started = false;
      generation += 1;
      if (reconnectTimer) clearTimeout(reconnectTimer);
      if (pollTimer) clearInterval(pollTimer);
      if (heartbeatTimer) clearInterval(heartbeatTimer);
      reconnectTimer = null;
      pollTimer = null;
      heartbeatTimer = null;
      socket?.close();
      socket = null;
      this.connected = false;
      this.unreadCount = 0;
      this.lastCreated = null;
    },

    async refreshUnreadCount() {
      if (!this.eligible()) return;
      try {
        const result = await useAuthStore()
          .api()
          .getPage<AppNotification>('/api/v1/notifications?unreadOnly=true&page=1&perPage=1');
        this.unreadCount = result.meta?.total ?? result.items.length;
      } catch {
        // Badge stays at its last known value; the next poll
        // or reconnect resynchronizes it.
      }
    },

    async connect(currentGeneration: number) {
      if (!started || currentGeneration !== generation || !this.eligible()) return;
      let ticket: NotificationWsTicket;
      try {
        ticket = await useAuthStore()
          .api()
          .post<NotificationWsTicket>('/api/v1/notifications/ws-ticket');
      } catch {
        this.scheduleReconnect(currentGeneration);
        return;
      }
      if (!started || currentGeneration !== generation) return;
      const config = useRuntimeConfig();
      const url = notificationWsUrl(config.public.apiBaseUrl as string, ticket);
      const ws = new WebSocket(url);
      socket = ws;
      ws.onmessage = (message) => {
        if (currentGeneration !== generation) return;
        try {
          const event = JSON.parse(String(message.data)) as NotificationRealtimeEvent;
          this.applyEvent(event);
        } catch {
          // Unknown/malformed frames are ignored; REST stays
          // the source of truth.
        }
      };
      ws.onclose = () => {
        if (socket === ws) socket = null;
        if (heartbeatTimer) clearInterval(heartbeatTimer);
        heartbeatTimer = null;
        this.connected = false;
        this.scheduleReconnect(currentGeneration);
      };
      ws.onerror = () => {
        // `onclose` always follows and owns the reconnect.
        ws.close();
      };
    },

    scheduleReconnect(currentGeneration: number) {
      if (!started || currentGeneration !== generation || reconnectTimer) return;
      const delay =
        Math.min(MAX_RECONNECT_DELAY_MS, 1000 * 2 ** reconnectAttempt) +
        Math.floor(Math.random() * 250);
      reconnectAttempt += 1;
      reconnectTimer = setTimeout(() => {
        reconnectTimer = null;
        void this.connect(currentGeneration);
      }, delay);
    },

    applyEvent(event: NotificationRealtimeEvent) {
      switch (event.type) {
        case 'connected':
          this.connected = true;
          this.unreadCount = event.unreadCount;
          reconnectAttempt = 0;
          if (heartbeatTimer) clearInterval(heartbeatTimer);
          heartbeatTimer = setInterval(
            () => {
              if (socket?.readyState === WebSocket.OPEN) {
                socket.send(JSON.stringify({ type: 'ping' }));
              }
            },
            Math.max(10, event.heartbeatSeconds - 5) * 1000,
          );
          break;
        case 'notification.created':
          this.unreadCount += 1;
          this.lastCreated = event.notification;
          this.revision += 1;
          break;
        case 'notification.read':
        case 'notification.read_all':
          // Read state may have changed in another tab/device;
          // the REST count is authoritative, no local arithmetic.
          this.revision += 1;
          void this.refreshUnreadCount();
          break;
        case 'pong':
          break;
        default:
          // Forward compatibility: ignore unknown frame types.
          break;
      }
    },
  },
});
