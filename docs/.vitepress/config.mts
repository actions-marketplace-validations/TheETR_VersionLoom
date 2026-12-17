import { defineConfig } from 'vitepress'

const repo = 'https://github.com/TheETR/VersionLoom'

export default defineConfig({
  title: 'VersionLoom',
  description: 'One release for every Minecraft version your plugin or mod supports, built, tested and kept up to date by GitHub Actions.',
  base: '/VersionLoom/',
  lang: 'en-US',
  cleanUrls: true,
  lastUpdated: true,
  head: [
    ['link', { rel: 'icon', type: 'image/svg+xml', href: '/VersionLoom/mark.svg' }],
    ['meta', { property: 'og:title', content: 'VersionLoom' }],
    ['meta', { property: 'og:description', content: 'One release for every Minecraft version your plugin or mod supports.' }],
  ],
  markdown: {
    // The docs show {{placeholders}} inside inline code; keep Vue from reading them as expressions.
    config(md) {
      const inline = md.renderer.rules.code_inline!
      md.renderer.rules.code_inline = (tokens, idx, options, env, self) =>
        inline(tokens, idx, options, env, self).replace(/^<code/, '<code v-pre')
    },
  },
  themeConfig: {
    logo: '/mark.svg',
    nav: [
      { text: 'Guide', link: '/getting-started' },
      { text: 'Reference', link: '/reference' },
      { text: 'Template', link: `${repo}-Template` },
      { text: 'Releases', link: `${repo}/releases` },
    ],
    sidebar: [
      {
        text: 'Guide',
        items: [
          { text: 'Getting started', link: '/getting-started' },
          { text: 'Configuration', link: '/configuration' },
          { text: 'Platforms', link: '/platforms' },
          { text: 'Server test', link: '/server-test' },
          { text: 'Uploads to stores', link: '/uploads' },
          { text: 'Compatibility card and table', link: '/compatibility-table' },
          { text: 'Preprocessor', link: '/preprocess' },
          { text: 'Release notes and Discord', link: '/announce' },
          { text: 'Labs: older versions', link: '/labs' },
          { text: 'Adaptive builds', link: '/adapt' },
        ],
      },
      {
        text: 'More',
        items: [
          { text: 'How it works', link: '/how-it-works' },
          { text: 'Reference', link: '/reference' },
        ],
      },
    ],
    socialLinks: [{ icon: 'github', link: repo }],
    editLink: { pattern: `${repo}/edit/main/docs/:path`, text: 'Edit this page on GitHub' },
    search: { provider: 'local' },
    outline: { level: [2, 3] },
    footer: {
      message: 'Released under the MIT License.',
      copyright: 'VersionLoom by TheETR',
    },
  },
})
