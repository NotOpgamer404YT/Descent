import { describe, expect, it } from "vitest";
import { validateApiKey, validateEndpoint, validateUsername } from "./validation";

describe("setup wizard validation", () => {
  it("rejects empty username", () => expect(validateUsername("  ")).not.toBeNull());
  it("accepts and trims usernames", () => expect(validateUsername("  Naaz ")).toBeNull());
  it("rejects over-long username", () => expect(validateUsername("a".repeat(41))).not.toBeNull());
  it("endpoint requires https except localhost", () => {
    expect(validateEndpoint("https://api.example.com/v1")).toBeNull();
    expect(validateEndpoint("http://localhost:11434/v1")).toBeNull();
    expect(validateEndpoint("http://api.example.com/v1")).not.toBeNull();
  });
  it("rejects short api keys", () => {
    expect(validateApiKey("short")).not.toBeNull();
    expect(validateApiKey("sk-12345678")).toBeNull();
  });
});
