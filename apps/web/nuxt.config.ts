// Nuxt 4 web application: SSR for public pages, SPA for dashboards.
export default defineNuxtConfig({
  modules: ['@nuxt/ui'],
  runtimeConfig: { public: { apiBaseUrl: process.env.API_BASE_URL || 'http://localhost:8080' } },
});
