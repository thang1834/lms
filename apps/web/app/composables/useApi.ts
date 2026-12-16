import type { ApiClient } from '@lms/api-client';

/** The shared API client bound to the Pinia auth session. */
export function useApi(): ApiClient {
  return useAuthStore().api();
}
