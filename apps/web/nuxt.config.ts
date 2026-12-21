// Nuxt 4 web application: SSR for public pages, SPA for dashboards.
export default defineNuxtConfig({
  modules: ['@nuxt/ui', '@pinia/nuxt'],
  // Accessibility preference styles (feature 80):
  // reduced motion, high contrast, focus ring.
  css: ['~/assets/css/accessibility.css'],
  app: {
    head: {
      // Vietnamese by default; useClientExperience
      // switches the lang attribute with the user's
      // stored locale preference (feature 80).
      htmlAttrs: { lang: 'vi' },
      meta: [
        { name: 'theme-color', content: '#0f766e' },
        {
          name: 'description',
          content:
            'Nền tảng quản lý trung tâm đào tạo: lớp học, lịch học, điểm danh, học phí và học tập trực tuyến.',
        },
      ],
      link: [
        { rel: 'manifest', href: '/manifest.webmanifest' },
        { rel: 'icon', type: 'image/svg+xml', href: '/icons/icon.svg' },
        { rel: 'apple-touch-icon', href: '/icons/icon.svg' },
      ],
    },
  },
  alias: {
    // Shared client used by web now and desktop/mobile later; resolved
    // to source inside the monorepo until packages are published.
    '@lms/api-client': new URL('../../packages/api-client/src/index.ts', import.meta.url)
      .pathname,
    '@lms/shared': new URL('../../packages/shared/src/index.ts', import.meta.url).pathname,
  },
  routeRules: {
    // Security headers on every web response (phase 9 hardening,
    // issue #13; security rules section 5). The CSP stays at the
    // directives Nuxt can honour today -- no framing, no foreign
    // base/form targets -- and tightens further only with nonce
    // support; microphone stays self-only for voice-note feedback,
    // every other device feature is denied.
    '/**': {
      headers: {
        'X-Content-Type-Options': 'nosniff',
        'X-Frame-Options': 'DENY',
        'Referrer-Policy': 'strict-origin-when-cross-origin',
        'Content-Security-Policy':
          "frame-ancestors 'none'; base-uri 'self'; form-action 'self'",
        'Permissions-Policy':
          'accelerometer=(), camera=(), geolocation=(), gyroscope=(), magnetometer=(), microphone=(self), payment=(), usb=()',
        'Cross-Origin-Opener-Policy': 'same-origin',
        'X-Permitted-Cross-Domain-Policies': 'none',
      },
    },
    // The portal needs the client-side session, so it renders as SPA.
    '/dashboard/**': { ssr: false },
  },
  runtimeConfig: { public: { apiBaseUrl: process.env.API_BASE_URL || 'http://localhost:8080' } },
});
