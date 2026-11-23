import { createContext, useContext } from "react";

export const settingsSections = [
  "Audio",
  "Push-to-talk",
  "Runtime",
  "AI provider",
] as const;
export type SettingsSection = (typeof settingsSections)[number];
export const SettingsNavigation = createContext<{
  section: SettingsSection;
  providerSetup?: boolean;
  select: (section: SettingsSection) => void;
} | null>(null);
export const useSettingsNavigation = () => useContext(SettingsNavigation);
