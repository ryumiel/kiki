import { createContext, useContext } from "react";

export const settingsSections = ["Audio", "Push-to-talk", "Runtime"] as const;
export type SettingsSection = (typeof settingsSections)[number];
export const SettingsNavigation = createContext<{
  section: SettingsSection;
  select: (section: SettingsSection) => void;
} | null>(null);
export const useSettingsNavigation = () => useContext(SettingsNavigation);
