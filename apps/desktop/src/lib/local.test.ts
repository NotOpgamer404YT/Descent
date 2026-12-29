import { describe, expect, it } from "vitest";
import { PROVIDERS } from "./providers";

describe("local AI providers (v0.3.0)", () => {
  it("classifies Ollama, LM Studio and llama.cpp as local", () => {
    for (const id of ["ollama", "lmstudio", "llamacpp"]) {
      expect(PROVIDERS.find((p) => p.id === id)?.local).toBe(true);
    }
  });
  it("defaults Ollama to a Qwen model on localhost", () => {
    const o = PROVIDERS.find((p) => p.id === "ollama")!;
    expect(o.defaultModel.toLowerCase()).toContain("qwen");
    expect(o.defaultEndpoint).toContain("localhost:11434");
  });
  it("cloud providers remain cloud", () => {
    for (const id of ["openai", "gemini", "anthropic", "groq"]) {
      expect(PROVIDERS.find((p) => p.id === id)?.local).toBe(false);
    }
  });
});
