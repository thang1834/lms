// Nuxt 4 web application: SSR for public pages, SPA for dashboards.
export default defineNuxtConfig({
  modules: ['@nuxt/ui', '@pinia/nuxt'],
  alias: {
    // Shared client used by web now and desktop/mobile later; resolved
    // to source inside the monorepo until packages are published.
    '@lms/api-client': new URL('../../packages/api-client/src/index.ts', import.meta.url)
      .pathname,
  },
  routeRules: {
    // The portal needs the client-side session, so it renders as SPA.
    '/dashboard/**': { ssr: false },
  },
  runtimeConfig: { public: { apiBaseUrl: process.env.API_BASE_URL || 'http://localhost:8080' } },
});
