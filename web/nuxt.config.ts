export default defineNuxtConfig({
  compatibilityDate: '2026-12-01',
  ssr: false, // static SPA, embedded into crosslink-server via rust-embed
  devtools: { enabled: false },
})
