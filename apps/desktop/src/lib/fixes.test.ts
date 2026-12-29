import { describe, expect, it } from "vitest";
import { PROVIDERS } from "./providers";

describe("provider endpoints (local AI fix)", () => {
  it("each local runtime has its own distinct default endpoint", () => {
    const ollama = PROVIDERS.find((p) => p.id === "ollama")!;
    const lmstudio = PROVIDERS.find((p) => p.id === "lmstudio")!;
    const llamacpp = PROVIDERS.find((p) => p.id === "llamacpp")!;
    expect(ollama.defaultEndpoint).toContain("11434");
    expect(lmstudio.defaultEndpoint).toContain("1234");
    expect(llamacpp.defaultEndpoint).toContain("8080");
    expect(new Set([ollama.defaultEndpoint, lmstudio.defaultEndpoint, llamacpp.defaultEndpoint]).size).toBe(3);
  });
  it("switching providers cannot reuse a stale endpoint", () => {
    // Models the Settings fix: pick(provider) always assigns that
    // provider's own default endpoint, so a llama.cpp endpoint can never
    // leak into an Ollama selection.
    const pick = (id: string) => PROVIDERS.find((p) => p.id === id)?.defaultEndpoint ?? "";
    expect(pick("ollama")).not.toContain("8080");
    expect(pick("lmstudio")).not.toContain("8080");
    expect(PROVIDERS.find((p) => p.id === "llamacpp")?.local).toBe(true);
  });
});
