const CORE_BASE_URL = "http://127.0.0.1:7201";

async function requestJson(path: string): Promise<unknown> {
  const response = await fetch(`${CORE_BASE_URL}${path}`);
  if (!response.ok) {
    throw new Error(`Core API ${response.status}`);
  }
  return response.json() as Promise<unknown>;
}

export async function getHealth(): Promise<unknown> {
  return requestJson("/health");
}

export async function getState(): Promise<unknown> {
  return requestJson("/v1/state");
}
