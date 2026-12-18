import {
  capabilitiesFor,
  currentPlatform,
  platformLabelVi,
  type PlatformCapabilities,
  type PlatformKind,
} from '@lms/shared';

/**
 * The surface this build runs on (web, desktop shell or mobile shell)
 * plus the native capabilities actually wired today. Detection runs
 * once per session; the dashboard is SPA-only, so there is no SSR
 * hydration mismatch when a Tauri shell hosts the same build.
 */
export function usePlatform(): {
  kind: PlatformKind;
  labelVi: string;
  capabilities: PlatformCapabilities;
} {
  const kind = useState<PlatformKind>('platform-kind', () => currentPlatform());
  return {
    kind: kind.value,
    labelVi: platformLabelVi(kind.value),
    capabilities: capabilitiesFor(kind.value),
  };
}
