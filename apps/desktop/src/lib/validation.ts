export const MAX_USERNAME_LEN = 40;
export function validateUsername(raw: string): string | null {
  const name = raw.trim();
  if (!name) return "Please enter a name.";
  if ([...name].length > MAX_USERNAME_LEN) return `Keep it to ${MAX_USERNAME_LEN} characters or fewer.`;
  if (/[\u0000-\u001f]/.test(name)) return "That name contains characters that aren't allowed.";
  return null;
}
export function validateEndpoint(raw: string): string | null {
  const ep = raw.trim();
  if (!ep) return "Enter the API endpoint, e.g. https://example.com/v1";
  if (ep.startsWith("https://") || ep.startsWith("http://localhost") || ep.startsWith("http://127.0.0.1")) return null;
  return "Endpoint must start with https:// (http://localhost is allowed for local models).";
}
export function validateApiKey(raw: string): string | null {
  if (raw.trim().length < 8) return "That key looks too short — check that you pasted the whole key.";
  return null;
}
