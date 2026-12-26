# AI Integration Design

## Philosophy

Lumenark treats AI as a **pluggable, user-controlled subsystem**, not a cloud
dependency. Every AI feature must work fully offline with local models. Hosted
providers are an opt-in convenience. The user decides — per feature — what
engine processes their images.

## Core Principles

1. **Local-first.** Every AI capability has at least one local provider option.
2. **User choice.** Settings let the user pick a provider per capability
   (denoise, sharpen, mask, tag, cull, etc.).
3. **Transparent.** The UI always shows which provider processed an image and
   whether data left the machine.
4. **Private.** No image data is sent to a hosted provider without explicit,
   per-provider opt-in. A clear "cloud" badge is shown when a hosted provider
   is active.
5. **Extensible.** New providers implement a single trait and register
   themselves. Community providers are expected.

## Provider Trait

```rust
#[async_trait]
pub trait AiProvider: Send + Sync {
    /// Unique identifier, e.g. "candle-local", "mistral-cloud", "ollama-llava"
    fn id(&self) -> &str;

    /// Human-readable name shown in settings UI
    fn display_name(&self) -> &str;

    /// What this provider can do
    fn capabilities(&self) -> &[AiCapability];

    /// Whether this provider sends data off-machine
    fn is_remote(&self) -> bool;

    /// Configure from user settings (API keys, endpoints, model paths)
    fn configure(&mut self, config: &ProviderConfig) -> Result<(), AiError>;

    /// Health check — is the provider ready to serve requests?
    async fn health_check(&self) -> Result<ProviderHealth, AiError>;

    /// Execute an AI operation
    async fn run(&self, request: AiRequest) -> Result<AiResponse, AiError>;
}

pub enum AiCapability {
    Denoise,
    Sharpen,
    SuperResolution,
    SubjectMasking,
    SkyMasking,
    BackgroundMasking,
    AutoTagging,
    CullingAssist,       // closed eyes, blur, missed focus detection
    ContentAwareRemove,  // generative fill / object removal
    NaturalLanguageEdit, // "make the sky more dramatic" → edit graph ops
}

pub struct AiRequest {
    pub capability: AiCapability,
    pub image: ImagePayload,       // tile, preview, or full-res — provider decides
    pub parameters: serde_json::Value,
    pub cancellation: CancellationToken,
}

pub struct AiResponse {
    pub result: AiResult,          // mask, edited image, tags, scores, etc.
    pub provider_id: String,
    pub duration_ms: u64,
    pub was_remote: bool,
}
```

## Provider Categories

Today, the app has a simple built-in denoise, local ONNX models with `tract` (3), and Ollama (4). The others are planned.

### 1. Local — Pure Rust (`candle`, planned)

- ** crate:** `candle-core`, `candle-nn`, `candle-transformers`
- **Models:** ONNX-format models converted to candle, or native safetensors
- **Best for:** Denoise, sharpen, super-resolution, subject masking (segmentation
  models like MODNet, BackgroundMattingV2)
- **Hardware:** CPU + CUDA/Metal/Vulkan via candle's backends
- **License:** MIT OR Apache-2.0

### 2. Local — ONNX Runtime (`ort`, planned)

- **Crate:** `ort` (Rust bindings for ONNX Runtime)
- **Models:** Vast ONNX model zoo — most state-of-the-art vision models ship ONNX
- **Best for:** Maximum model compatibility, AI denoise (e.g. models from
  Adobe-style research), super-resolution (Real-ESRGAN ONNX variants)
- **Hardware:** CPU, CUDA, DirectML (Windows), CoreML (macOS), NNAPI
- **License:** MIT bindings; ONNX Runtime is MIT

### 3. Local — tract + tract-wgpu (image inference foundation)

- **Crates:** `tract-onnx`, `tract-wgpu`
- **Models:** User-selected local ONNX image-to-image models. Only the small models that find people and the sky are bundled (`lumenark-people`, ADR-045, 048); nothing is downloaded automatically
- **Best for:** Denoise and super-resolution inference foundation
- **Hardware:** wgpu on Vulkan, Metal, or DX12 when available; CPU tract only when no compatible GPU exists. The wgpu backend is alpha, so model operator coverage is validated during health checks
- **Coverage:** Sixteen generated operator fixtures pass with exact outputs on CPU and wgpu. Direct PixelShuffle uses a public CRD-equivalent axis expansion and both DepthToSpace modes pass. Pad supports opset-11 attributes and opset-13 `int64_data` or little-endian `raw_data` initializers in constant, reflection, and edge modes through public typed padding and in-memory normalization; source bytes are not edited or reserialized. Negative/cropping pads, axes inputs, malformed initializers, and shared pads initializers fail explicitly. Generated coverage does not replace real-model validation
- **Real-model check:** The authorized Apache-2.0 ONNX Model Zoo ×3 graph (240,078 bytes) executed on CPU and RTX 5070 wgpu with identical outputs; independent raw-weight calculations matched 27 sampled outputs within `2.98e-7`. Its actual input is fixed at one-channel 224×224, and PixelShuffle is decomposed into Reshape/Transpose operations. YCbCr/chroma adaptation and fixed-spatial tiling need specification, and real direct PixelShuffle/DepthToSpace validation remains open
- **License:** MIT OR Apache-2.0
- **Color contract:** Canonical linear sRGB `f32` tiles preserve negative and above-white samples. Model adapters declare tensor layout, channel order, color encoding, primaries, and accepted ranges. Unsupported values produce an error instead of silent clipping
- **Health checks:** Every configured model must complete a representative inference using adapter-valid midpoint samples. Execution failures and output-contract violations report the provider as unavailable
- **Tiling:** Dynamic local models can declare a core tile size and sufficient input halo. Extended tiles are cropped using the declared output scale and assembled with their alpha channel; fixed-size and global models must use whole-image inference
- **Caching:** A four-entry LRU cache reuses prepared pipelines only for identical model content, capability, adapter metadata, input shape, resolved runtime choice, and wgpu adapter identity. Runtime selection and adapter identity are refreshed before every lookup. Reconfiguration clears the cache; health checks always load and execute current model files

Denoise and super-resolution can use different model paths and adapter metadata through the same provider. Existing PNG payloads for vision-language providers remain separate from this linear image-inference contract.

### 4. Local — Ollama (LLM server)

- **Crate:** `reqwest`, with our own requests
- **Models:** LLaVA, BakLLaVA, or other vision-language models for natural-language
  editing, auto-tagging, and culling assistance
- **Best for:** Natural language edit commands, semantic tagging, EXIF-aware
  descriptions
- **Hardware:** Runs on user's Ollama instance (localhost)

### 5. Hosted — Mistral AI (planned)

- **API:** `https://api.mistral.ai/v1/`
- **Models:** Pixtral (vision), Mistral Large (text)
- **Best for:** Natural-language editing, auto-tagging, culling descriptions,
  smart folder suggestions
- **Auth:** User-supplied API key stored in OS keychain (via `keyring` crate)

### 6. Hosted — Anthropic Claude (planned)

- **API:** `https://api.anthropic.com/v1/`
- **Models:** Claude with vision
- **Best for:** Natural-language editing, culling assistance, metadata generation
- **Auth:** User-supplied API key in OS keychain

### 7. Hosted — OpenAI-compatible (planned)

- **API:** Any OpenAI-compatible endpoint (OpenAI, Groq, Together, self-hosted
  vLLM, etc.)
- **Best for:** Maximum flexibility — users can point at any provider
- **Auth:** User-supplied API key + configurable base URL

## Per-Capability Routing

Settings store a routing table mapping each capability to a provider ID:

```toml
# Example: lumenark.toml (user settings)
[ai.routing]
denoise = "ort-local-realesrgan"
sharpen = "candle-local-sharpen"
subject_masking = "ort-local-modnet"
auto_tagging = "mistral-cloud"
culling_assist = "ollama-llava"
natural_language_edit = "claude-cloud"

[ai.providers.mistral-cloud]
api_key_ref = "keychain:mistral"   # stored in OS keychain, not plaintext
model = "pixtral-12b"

[ai.providers.ort-local-realesrgan]
model_path = "~/.local/share/lumenark/models/RealESRGAN-x4.onnx"
threads = 8
```

The settings show only capabilities that the app uses, with the providers that
can run them. At the moment this is auto-tagging with Ollama. A "cloud" icon
appears if photos are sent to another computer, which the user must allow.

## MCP Exposure

The full MCP specification reserves these AI operations for a follow-up phase:

- `ai_denoise` — apply AI denoise to image(s)
- `ai_mask_subject` — generate a subject mask
- `ai_auto_tag` — generate keyword suggestions
- `ai_cull` — rate images for focus/exposure/closed eyes
- `ai_natural_edit` — apply a natural-language edit instruction

They are **not registered by the Phase 2 headless server**. When implemented,
each call must resolve through the same routing table and remote-image consent
checks as the UI, so an MCP client respects the user's provider preferences.
See `docs/mcp-server.md` and `docs/roadmap.md` for the current boundary.

## Security Considerations

- **API keys** are stored in the OS keychain (`keyring` crate), never in
  plaintext config files.
- **Remote provider warning:** before the first remote AI operation, the user
  must acknowledge a dialog explaining that image data will leave the machine.
- **Local model sandbox:** local inference runs in-process but models are
  loaded from user-specified paths; no auto-download without consent.
- **Model licenses:** user-selected local models remain the user's responsibility. Any future bundled or automatically downloaded weights require a commercial-output license review under the platform policy.
- **No telemetry:** Lumenark collects zero telemetry. AI usage never phones home.
