import { defineConfig } from 'vitepress'
import tailwindcss from '@tailwindcss/vite'

export default defineConfig({
  title: 'scriber',
  description:
    'Query, search, and analyze coding agent sessions across 21 harnesses (Claude Code, Codex, Antigravity, Cursor, Copilot, Goose, Zed, Pi, OMP, Gemini CLI, OpenCode, Cline, Roo, Kilo, Droid, Kiro, Vibe, Crush, OpenHands, OpenClaw) from one fast Rust CLI.',
  base: '/scriber/',
  appearance: 'dark',

  vite: {
    plugins: [tailwindcss()],
    server: {
      allowedHosts: true,
    },
  },

  head: [
    [
      'link',
      { rel: 'icon', href: '/scriber/favicon.svg', type: 'image/svg+xml' },
    ],
    ['meta', { name: 'theme-color', content: '#0B0E13' }],
    ['meta', { property: 'og:type', content: 'website' }],
    ['meta', { property: 'og:title', content: 'scriber' }],
    [
      'meta',
      { property: 'og:image', content: 'https://utensils.io/scriber/logo.png' },
    ],
    [
      'meta',
      {
        property: 'og:description',
        content:
          'Query, search, and analyze coding agent sessions across 21 harnesses with git worktree rollup and zstd-compressed SQLite + FTS5.',
      },
    ],
  ],

  lastUpdated: true,

  markdown: {
    theme: {
      light: 'catppuccin-latte',
      dark: 'catppuccin-mocha',
    },
  },

  sitemap: {
    hostname: 'https://utensils.github.io/scriber/',
  },

  themeConfig: {
    logo: '/logo.svg',
    siteTitle: 'scriber',

    nav: [
      { text: 'Guide', link: '/guide/' },
      { text: 'Commands', link: '/commands/' },
      { text: 'Reference', link: '/reference/' },
      {
        text: 'v0.18.2', // x-release-plz-version
        items: [
          {
            text: 'Changelog',
            link: 'https://github.com/utensils/scriber/releases',
          },
          {
            text: 'crates.io',
            link: 'https://crates.io/crates/scriber-cli',
          },
        ],
      },
    ],

    sidebar: {
      '/guide/': [
        {
          text: 'Getting Started',
          items: [
            { text: 'What is scriber?', link: '/guide/' },
            { text: 'Installation', link: '/guide/installation' },
            { text: 'Quickstart', link: '/guide/quickstart' },
            { text: 'How it works', link: '/guide/architecture' },
          ],
        },
        {
          text: 'Using scriber',
          items: [
            { text: 'Providers & filtering', link: '/guide/providers' },
            { text: 'The index', link: '/guide/indexing' },
            { text: 'JSON output', link: '/guide/json-output' },
            { text: 'Color & terminal', link: '/guide/color' },
            { text: 'Shell completions', link: '/guide/completions' },
            { text: 'Watch mode', link: '/guide/watch' },
          ],
        },
        {
          text: 'Integrations',
          items: [{ text: 'Agent Skills', link: '/guide/skill' }],
        },
        {
          text: 'Reference',
          items: [
            { text: 'Recipes', link: '/guide/recipes' },
            { text: 'Troubleshooting', link: '/guide/troubleshooting' },
          ],
        },
      ],
      '/commands/': [
        {
          text: 'Core Commands',
          items: [
            { text: 'Overview', link: '/commands/' },
            { text: 'projects', link: '/commands/projects' },
            { text: 'sessions', link: '/commands/sessions' },
            { text: 'show', link: '/commands/show' },
            { text: 'search', link: '/commands/search' },
            { text: 'cost', link: '/commands/cost' },
            { text: 'stats', link: '/commands/stats' },
            { text: 'export', link: '/commands/export' },
            { text: 'sync', link: '/commands/sync' },
          ],
        },
        {
          text: 'System',
          items: [
            { text: 'mcp', link: '/commands/mcp' },
            { text: 'watch', link: '/commands/watch' },
            { text: 'skills', link: '/commands/skills' },
            { text: 'completions', link: '/commands/completions' },
            { text: 'update', link: '/commands/update' },
          ],
        },
      ],
      '/reference/': [
        {
          text: 'Reference',
          items: [
            { text: 'Overview', link: '/reference/' },
            { text: 'File layout', link: '/reference/files' },
            { text: 'Index schema', link: '/reference/schema' },
            { text: 'Library API', link: '/reference/library' },
            { text: 'Pricing model', link: '/reference/pricing' },
            { text: 'Environment', link: '/reference/environment' },
          ],
        },
      ],
    },

    socialLinks: [
      { icon: 'github', link: 'https://github.com/utensils/scriber' },
    ],

    search: {
      provider: 'local',
    },

    footer: {
      message: 'Released under the MIT License.',
      copyright:
        'Copyright © <a href="https://jamesbrink.online/">James Brink</a>',
    },

    editLink: {
      pattern: 'https://github.com/utensils/scriber/edit/main/website/:path',
      text: 'Edit this page on GitHub',
    },

    outline: {
      level: [2, 3],
    },
  },
})
