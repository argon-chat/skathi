import en from "./en";
import zhCN from "./zh-cn";

export type LandingCopy = typeof en;

export interface LanguageLink {
  lang: string;
  name: string;
  ogLocale: string;
  path: string;
}

export interface Locale extends LanguageLink {
  path: "/" | `/${string}/`;
  copy: LandingCopy;
}

export const defaultLocale: Locale = { lang: "en", name: "English", ogLocale: "en_US", path: "/", copy: en };
export const locales: readonly Locale[] = [
  defaultLocale,
  { lang: "zh-CN", name: "简体中文", ogLocale: "zh_CN", path: "/zh-cn/", copy: zhCN },
];

export function localeForPage(id: string): Locale {
  return locales.find((locale) => locale !== defaultLocale && `/${id}/`.startsWith(locale.path)) ?? defaultLocale;
}
