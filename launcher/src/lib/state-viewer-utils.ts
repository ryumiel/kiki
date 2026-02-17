export function formatSectionTitle(key: string): string {
  const snakeParts = key.split('_');
  
  const allParts = snakeParts.flatMap(part => 
    part.replace(/([a-z])([A-Z])/g, '$1 $2').split(' ')
  );
  
  return allParts
    .map(word => word.charAt(0).toUpperCase() + word.slice(1).toLowerCase())
    .join(' ');
}

export function buildSections(data: Record<string, unknown> | null): Array<{ key: string; title: string; value: unknown }> {
  if (!data) return [];
  
  return Object.entries(data).map(([key, value]) => ({
    key,
    title: formatSectionTitle(key),
    value
  }));
}
