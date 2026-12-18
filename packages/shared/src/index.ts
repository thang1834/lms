/**
 * Shared logic for the web, desktop and mobile shells (ADR-0009).
 * Business rules stay in the backend and `packages/api-client`; this
 * package only holds surface/platform concerns every shell needs.
 */
export {
  capabilitiesFor,
  createMemoryTokenStorage,
  currentPlatform,
  detectPlatform,
  platformLabelVi,
  resolveApiBaseUrl,
} from "./platform";
export type {
  PlatformCapabilities,
  PlatformEnvironment,
  PlatformKind,
  TokenStorage,
} from "./platform";
