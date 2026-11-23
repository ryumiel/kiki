import { createContext, useContext } from "react";
import type { RioProviderControls } from "../views/RioProviderControls";

export const settingsSections = [
  "Audio",
  "Push-to-talk",
  "Runtime",
  "AI provider",
] as const;
export type SettingsSection = (typeof settingsSections)[number];
export const SettingsNavigation = createContext<{
  section: SettingsSection;
  ProviderControls?: typeof RioProviderControls;
  select: (section: SettingsSection) => void;
} | null>(null);
export const useSettingsNavigation = () => useContext(SettingsNavigation);
