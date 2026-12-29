import type { Metadata } from "next";
import "./globals.css";

import {
  DEFAULT_THEME_MODE,
  DEFAULT_THEME_PREFERENCE,
} from "@/design/theme/themePreference";
import { ThemePrepaintScript } from "@/design/theme/ThemePrepaintScript";
import { ThemeProvider } from "@/design/theme/ThemeProvider";

export const metadata: Metadata = {
  title: "Fullmag Control Room",
  description: "Modular Fullmag frontend v2 control room for web and desktop.",
  icons: {
    icon: [
      { url: "/brand/fullmag-favicon.svg", type: "image/svg+xml" },
      { url: "/favicon.ico", sizes: "16x16 32x32 48x48 64x64" },
    ],
    shortcut: "/favicon.ico",
  },
};

export default function RootLayout({
  children,
}: Readonly<{
  children: React.ReactNode;
}>) {
  return (
    <html
      lang="en"
      data-theme={DEFAULT_THEME_MODE}
      data-theme-preference={DEFAULT_THEME_PREFERENCE}
      suppressHydrationWarning
    >
      <head>
        <meta name="color-scheme" content="light dark" />
        <ThemePrepaintScript />
        <link
          rel="preload"
          href="/fonts/InterVariable-v4.1.woff2"
          as="font"
          type="font/woff2"
          crossOrigin="anonymous"
        />
      </head>
      <body suppressHydrationWarning>
        <a href="#fm-main-content" className="fm-skip-link">
          Skip to main content
        </a>
        <ThemeProvider>{children}</ThemeProvider>
      </body>
    </html>
  );
}
