import { useCallback, useEffect, useState } from "react";
import type {
  CallabilityEntry,
  RecipientClass,
} from "../../core/testRecognitionApi";
import {
  listCapabilities,
  listRecipientClasses,
} from "../../core/testRecognitionApi";
import { CallabilityPanel } from "./CallabilityPanel";

/** Compatibility entry for existing projected and polling consumers. */
export function CallabilityView({
  projection,
}: {
  projection?: CallabilityEntry[];
} = {}) {
  return projection !== undefined ? (
    <CallabilityPanel entries={projection} />
  ) : (
    <ConnectedCallability />
  );
}
function ConnectedCallability() {
  const [entries, setEntries] = useState<CallabilityEntry[]>([]);
  const [recipientClasses, setRecipientClasses] = useState<RecipientClass[]>(
    [],
  );
  const [selectedClass, setSelectedClass] = useState<RecipientClass | "">("");
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const fetchEntries = useCallback(async () => {
    try {
      setEntries(await listCapabilities(selectedClass || undefined));
      setError(null);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, [selectedClass]);
  useEffect(() => {
    listRecipientClasses()
      .then(setRecipientClasses)
      .catch(() => {});
  }, []);
  useEffect(() => {
    setLoading(true);
    void fetchEntries();
    const timer = setInterval(fetchEntries, 2000);
    return () => clearInterval(timer);
  }, [fetchEntries]);
  return (
    <CallabilityPanel
      entries={entries}
      recipientClasses={recipientClasses}
      error={error}
      loading={loading}
      filterByClass={false}
      onClassChange={setSelectedClass}
    />
  );
}
