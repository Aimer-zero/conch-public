import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type ClipboardEvent,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { useAgentStore, type AgentState, type AgentTab } from "../../stores/agent";
import { useToastStore } from "../../stores/toast";
import type { ChatImage } from "../../lib/types";
import { ClipboardList, CornerDownLeft, ImagePlus, Paperclip, Shield, X, Zap } from "lucide-react";
import { AgentTargetControl } from "./AgentTargetControl";
import { BastionHelperPopover } from "./BastionHelperPopover";
import { agentWorkflows } from "../../lib/agentWorkflows";
import {
  detectBastionEvidence,
  formatEvidenceForAgent,
  getBastionRecipeMeta,
  type BastionEvidenceBundle,
} from "../../lib/bastionRecipes";
import { useI18n } from "../../lib/i18n";

export const MAX_COMPOSER_IMAGES = 4;
export const MAX_COMPOSER_IMAGE_BYTES = 4 * 1024 * 1024;
export const ALLOWED_IMAGE_MIMES = new Set(["image/png", "image/jpeg", "image/webp"]);

export function readImageFileToChatImage(file: File): Promise<ChatImage> {
  return new Promise((resolve, reject) => {
    if (!ALLOWED_IMAGE_MIMES.has(file.type)) {
      reject(new Error(`仅支持 PNG / JPEG / WebP 图片（当前：${file.type || "未知类型"}）`));
      return;
    }
    if (file.size > MAX_COMPOSER_IMAGE_BYTES) {
      reject(new Error(`单张图片不能超过 4 MiB（当前 ${(file.size / (1024 * 1024)).toFixed(1)} MiB）`));
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      const res = typeof reader.result === "string" ? reader.result : "";
      const commaIdx = res.indexOf(",");
      const dataBase64 = commaIdx >= 0 ? res.slice(commaIdx + 1) : res;
      if (!dataBase64) {
        reject(new Error("读取图片数据失败"));
        return;
      }
      resolve({ mimeType: file.type, dataBase64 });
    };
    reader.onerror = () => reject(new Error("读取图片文件失败"));
    reader.readAsDataURL(file);
  });
}

interface Props {
  tab: AgentTab;
  st: AgentState;
  inline: boolean;
  inputRef: RefObject<HTMLTextAreaElement | null>;
  input: string;
  onInputChange: (value: string) => void;
  onKeyDown: (e: KeyboardEvent<HTMLTextAreaElement>) => void;
  onSubmitSteer: () => void;
  inputDisabled: boolean;
  placeholder: string;
  busy: boolean;
  working: boolean;
  canSteer: boolean;
  attachment: string;
  onAttachmentChange: (value: string) => void;
  images?: ChatImage[];
  onImagesChange?: (images: ChatImage[]) => void;
  terminalSelection: string;
  onSelectWorkflow: (id: string, prompt: string) => void;
  onCancelProjectPrompt: () => void;
  onCancelRecipientPrompt: () => void;
  stopControl?: ReactNode;
}

export function AgentComposer({
  tab,
  st,
  inline,
  inputRef,
  input,
  onInputChange,
  onKeyDown,
  onSubmitSteer,
  inputDisabled,
  placeholder,
  busy,
  working,
  canSteer,
  attachment,
  onAttachmentChange,
  images = [],
  onImagesChange,
  terminalSelection,
  onSelectWorkflow,
  onCancelProjectPrompt,
  onCancelRecipientPrompt,
  stopControl,
}: Props) {
  const { en, t } = useI18n();
  const [workflowOpen, setWorkflowOpen] = useState(false);
  const [bastionOpen, setBastionOpen] = useState(false);
  const bastionWrapRef = useRef<HTMLDivElement>(null);
  const imageInputRef = useRef<HTMLInputElement>(null);
  const agent = () => useAgentStore.getState();

  const attachmentEvidence = useMemo(() => detectBastionEvidence(attachment), [attachment]);
  const inputEvidence = useMemo(() => detectBastionEvidence(input), [input]);
  const detectedEvidence = attachmentEvidence ?? inputEvidence;

  useEffect(() => {
    if (!bastionOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      if (bastionWrapRef.current && !bastionWrapRef.current.contains(e.target as Node)) {
        setBastionOpen(false);
      }
    };
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") setBastionOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [bastionOpen]);

  const attachBastionBundle = (bundle: BastionEvidenceBundle) => {
    const meta = getBastionRecipeMeta(bundle.recipeId);
    const recipeLabel = t(meta.labelKey);
    const formatted = formatEvidenceForAgent(bundle, "", en);
    onAttachmentChange(formatted);
    if (!input.trim()) {
      onInputChange(t("bastion.defaultQuestion", { recipe: recipeLabel }));
    }
    useToastStore
      .getState()
      .push("success", t("bastion.evidenceAttachedToast", { recipe: recipeLabel, lines: bundle.lineCount }));
    requestAnimationFrame(() => inputRef.current?.focus());
  };

  const appendImageFiles = async (files: File[]) => {
    if (!onImagesChange || !files.length) return;
    const push = useToastStore.getState().push;
    const remaining = MAX_COMPOSER_IMAGES - images.length;
    if (remaining <= 0) {
      push("error", `最多可附加 ${MAX_COMPOSER_IMAGES} 张截图/图片`);
      return;
    }
    const batch = files.slice(0, remaining);
    if (files.length > remaining) {
      push("error", `超出上限，仅附加前 ${remaining} 张图片（最多 ${MAX_COMPOSER_IMAGES} 张）`);
    }
    const added: ChatImage[] = [];
    for (const file of batch) {
      try {
        added.push(await readImageFileToChatImage(file));
      } catch (err) {
        push("error", err instanceof Error ? err.message : String(err));
      }
    }
    if (added.length) {
      onImagesChange([...images, ...added].slice(0, MAX_COMPOSER_IMAGES));
    }
  };

  const handlePaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    if (busy) return;
    const plainText = e.clipboardData?.getData("text/plain") ?? "";
    if (plainText) {
      const bundle = detectBastionEvidence(plainText);
      if (bundle) {
        e.preventDefault();
        attachBastionBundle(bundle);
        return;
      }
    }
    if (!onImagesChange) return;
    const items = Array.from(e.clipboardData?.items ?? []);
    const imageFiles = items
      .filter((item) => item.kind === "file" && ALLOWED_IMAGE_MIMES.has(item.type))
      .map((item) => item.getAsFile())
      .filter((f): f is File => f !== null);
    if (!imageFiles.length) return;
    const hasPlainText = Boolean(plainText);
    if (!hasPlainText) e.preventDefault();
    void appendImageFiles(imageFiles);
  };

  const handleImageFileChange = (e: ChangeEvent<HTMLInputElement>) => {
    const files = Array.from(e.target.files ?? []);
    e.target.value = "";
    void appendImageFiles(files);
  };

  const removeImageAt = (index: number) => {
    onImagesChange?.(images.filter((_, i) => i !== index));
  };

  const evidenceBanner = detectedEvidence && (
    <div
      data-testid="bastion-evidence-badge"
      className="mb-2 rounded-md border border-edge bg-bg px-2.5 py-1.5 text-[11px]"
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          <Shield size={12} className="shrink-0 text-ok" aria-hidden="true" />
          <span className="font-medium text-neutral-100">
            {t("bastion.evidenceBadge", {
              recipe: t(getBastionRecipeMeta(detectedEvidence.recipeId).labelKey),
              lines: detectedEvidence.lineCount,
            })}
          </span>
          {detectedEvidence.sections.slice(0, 4).map((sec) => (
            <span key={sec.name} className="rounded bg-raised px-1.5 py-0.5 font-mono text-[10px] text-weak">
              {sec.name}
            </span>
          ))}
          {detectedEvidence.sections.length > 4 && (
            <span className="font-mono text-[10px] text-weak">+{detectedEvidence.sections.length - 4}</span>
          )}
        </div>
        {attachmentEvidence && (
          <button
            type="button"
            disabled={busy}
            onClick={() => onAttachmentChange("")}
            aria-label={t("bastion.removeEvidence")}
            className="shrink-0 rounded p-0.5 text-weak transition-colors hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
          >
            <X size={12} aria-hidden="true" />
          </button>
        )}
      </div>
      {attachmentEvidence && (
        <details className="mt-1">
          <summary className="cursor-pointer text-[10px] text-weak hover:text-neutral-200">
            {t("bastion.previewEvidence")}
          </summary>
          <pre className="mt-1.5 max-h-32 overflow-y-auto whitespace-pre-wrap break-all rounded-md border border-edge bg-panel px-2 py-1.5 font-mono text-[10px] leading-relaxed text-neutral-300 select-text">
            {attachmentEvidence.redactedBody}
          </pre>
        </details>
      )}
    </div>
  );

  const imageStrip = images.length > 0 && (
    <div className="mb-2 flex flex-wrap items-center gap-2" aria-label="已附加图片">
      {images.map((img, idx) => (
        <div
          key={`${img.mimeType}-${idx}`}
          className="group relative flex items-center gap-1.5 rounded-lg border border-edge bg-bg/90 p-1 pr-6"
        >
          <img
            src={`data:${img.mimeType};base64,${img.dataBase64}`}
            alt={`附件截图 ${idx + 1}`}
            className="h-9 w-9 rounded object-cover"
          />
          <span className="font-mono text-[10px] uppercase text-weak">
            {img.mimeType.replace("image/", "")}
          </span>
          <button
            type="button"
            disabled={busy}
            aria-label={`移除图片 ${idx + 1}`}
            onClick={() => removeImageAt(idx)}
            className="absolute right-1 top-1 rounded p-0.5 text-weak hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
          >
            <X size={11} />
          </button>
        </div>
      ))}
    </div>
  );

  const steerControl = canSteer && input.trim().length > 0 && (
    <button
      type="button"
      onClick={onSubmitSteer}
      title={
        st.phase === "awaiting_approval" ? "拒绝当前命令并按输入内容引导" : "立即中止当前步骤并按新指令继续"
      }
      className="inline-flex shrink-0 items-center gap-1 rounded-md border border-accent/50 bg-accent/15 px-2 py-1 text-xs font-medium text-accent transition-colors hover:bg-accent/25"
    >
      {st.phase === "awaiting_approval" ? <CornerDownLeft size={12} /> : <Zap size={12} />}
      <span>{st.phase === "awaiting_approval" ? "改向发送" : "立即转向"}</span>
    </button>
  );

  const contextControls = (
    <>
      {st.projectPrompt && (
        <div
          role="group"
          aria-label="选择本次任务的项目"
          className="my-2 rounded-xl border border-warn/40 bg-warn/10 px-3 py-2 text-xs"
        >
          <p>找到多个项目，请选择本次任务的目标。</p>
          <div className="mt-2 flex flex-wrap gap-2">
            {st.projectPrompt.candidates.map((project) => (
              <button
                key={project.id}
                className="toolbar-button"
                title={project.directory}
                onClick={() => void agent().chooseProject(tab.id, project.id)}
              >
                {project.name} · {project.service || project.directory}
              </button>
            ))}
            <button className="toolbar-button" onClick={onCancelProjectPrompt}>
              取消选择
            </button>
          </div>
        </div>
      )}
      {st.recipientPrompt && (
        <div
          role="group"
          aria-label="模型服务已切换"
          className="my-2 rounded-xl border border-warn/40 bg-warn/10 px-3 py-2 text-xs"
        >
          <p>发送至 {st.recipientPrompt.label}。是否携带之前的对话和命令输出？</p>
          <p className="mt-1 whitespace-pre-wrap break-words text-weak">待发送：{st.recipientPrompt.text}</p>
          <div className="mt-2 flex flex-wrap gap-2">
            <button className="toolbar-button" onClick={() => void agent().chooseProvider(tab.id, false)}>
              仅发送本次，开始新任务
            </button>
            <button className="toolbar-button" onClick={() => void agent().chooseProvider(tab.id, true)}>
              携带旧历史继续
            </button>
            <button className="toolbar-button" onClick={onCancelRecipientPrompt}>
              取消
            </button>
          </div>
        </div>
      )}
      <div className="mt-2 flex flex-wrap items-center gap-2 border-t border-edge/70 pt-2">
        <AgentTargetControl
          tabId={tab.id}
          sid={tab.sessionId}
          target={st.target}
          disabled={busy || !!st.recipientPrompt || !!st.projectPrompt}
        />
        {!busy && (
          <details
            open={workflowOpen}
            onToggle={(e) => setWorkflowOpen(e.currentTarget.open)}
            className="relative text-[11px] text-weak"
          >
            <summary className="inline-flex w-fit cursor-pointer list-none items-center gap-1.5 rounded-full border border-edge bg-bg/80 px-2.5 py-1 text-[11px] text-neutral-300 transition-colors hover:border-accent/40 hover:text-neutral-100 [&::-webkit-details-marker]:hidden">
              <Zap size={12} className="text-accent" aria-hidden="true" />
              <span>运维流程</span>
            </summary>
            <div className="mt-2 flex flex-wrap gap-2 rounded-xl border border-edge bg-bg/95 p-2.5 shadow-lg">
              {agentWorkflows.map((workflow) => (
                <button
                  key={workflow.id}
                  type="button"
                  className="toolbar-button"
                  onClick={() => {
                    onSelectWorkflow(workflow.id, workflow.prompt);
                    setWorkflowOpen(false);
                  }}
                >
                  {workflow.title}
                </button>
              ))}
            </div>
          </details>
        )}
        {onImagesChange && (
          <>
            <input
              ref={imageInputRef}
              type="file"
              accept="image/png,image/jpeg,image/webp"
              multiple
              className="hidden"
              aria-label="选择截图文件"
              onChange={handleImageFileChange}
            />
            <button
              type="button"
              disabled={busy || images.length >= MAX_COMPOSER_IMAGES}
              onClick={() => imageInputRef.current?.click()}
              title="附加截图或监控面板图片（也支持直接粘贴，最多 4 张 × 4 MiB）"
              aria-label="添加截图或图片"
              className="inline-flex items-center gap-1 rounded-full border border-edge bg-bg/80 px-2.5 py-1 text-[11px] text-weak transition-colors hover:border-accent/40 hover:text-neutral-100 disabled:opacity-40"
            >
              <ImagePlus size={12} aria-hidden="true" />
              <span>图片{images.length > 0 ? ` (${images.length}/${MAX_COMPOSER_IMAGES})` : ""}</span>
            </button>
          </>
        )}
        {!busy && (
          <div ref={bastionWrapRef} className="relative">
            <button
              type="button"
              onClick={() => setBastionOpen((v) => !v)}
              title={t("bastion.triggerTitle")}
              aria-label={t("bastion.triggerAria")}
              aria-expanded={bastionOpen}
              className={`inline-flex items-center gap-1 rounded-md border px-2 py-1 text-[11px] transition-colors ${
                bastionOpen || detectedEvidence
                  ? "border-neutral-500/70 bg-raised text-neutral-100"
                  : "border-edge bg-bg text-weak hover:border-neutral-600 hover:text-neutral-100"
              }`}
            >
              <ClipboardList size={12} aria-hidden="true" />
              <span>{t("bastion.triggerLabel")}</span>
            </button>
            <BastionHelperPopover
              open={bastionOpen}
              onClose={() => setBastionOpen(false)}
              onInsertEvidence={attachBastionBundle}
            />
          </div>
        )}
        {!attachment && terminalSelection && (
          <button
            type="button"
            disabled={busy}
            onClick={() => onAttachmentChange(terminalSelection)}
            title="只引用当前选中的终端文本"
            className="inline-flex items-center gap-1 rounded-full border border-edge bg-bg/80 px-2.5 py-1 text-[11px] text-weak hover:text-accent"
          >
            <Paperclip size={12} />
            引用选区
          </button>
        )}
        {st.phase === "awaiting_approval" && (
          <span className="text-[11px] text-warn/90">可直接输入并回车，拒绝当前命令并引导 Agent 改方案</span>
        )}
        {working && <span className="text-[11px] text-weak">Enter 排队引导 · ⌘↵ 立即转向</span>}
        {st.recipient && (
          <p className="ml-auto rounded-full bg-bg/70 px-2.5 py-0.5 text-[11px] text-weak">
            对话及命令输出发送至 {st.recipient}
          </p>
        )}
      </div>
      {attachment && !attachmentEvidence && (
        <div className="mt-2 text-xs text-weak">
          <div className="flex items-center justify-between">
            <span>已引用终端选区 · {attachment.length} 字符</span>
            <button
              type="button"
              disabled={busy}
              onClick={() => onAttachmentChange("")}
              aria-label="移除附件"
            >
              <X size={12} />
            </button>
          </div>
          <textarea
            aria-label="终端选区附件"
            value={attachment}
            disabled={busy}
            maxLength={8000}
            rows={3}
            onChange={(e) => onAttachmentChange(e.target.value)}
            className="mt-1 w-full rounded-lg border border-edge bg-bg p-2 font-mono text-neutral-200"
          />
        </div>
      )}
    </>
  );

  if (inline) {
    return (
      <div className="agent-composer sticky bottom-0 z-10 mt-auto w-full bg-gradient-to-t from-bg via-bg/95 to-transparent pb-3 pt-2">
        <div className="mx-auto w-full max-w-[840px] px-8">
          <div className="rounded-2xl border border-edge bg-panel p-3.5 shadow-lg">
            {evidenceBanner}
            {imageStrip}
            <div className="flex items-start gap-3">
              <span
                className="agent-prompt mt-0.5 flex h-6 w-6 shrink-0 items-center justify-center rounded-lg bg-accent/15 font-mono text-[13px] text-accent"
                aria-hidden="true"
              >
                ›
              </span>
              <textarea
                ref={inputRef}
                data-agent-composer
                rows={1}
                disabled={inputDisabled}
                maxLength={8000}
                value={input}
                onChange={(e) => onInputChange(e.target.value)}
                onKeyDown={onKeyDown}
                onPaste={handlePaste}
                placeholder={placeholder}
                aria-label="Agent 输入"
                className="agent-inline-input min-w-0 flex-1 resize-none border-0 bg-transparent py-0.5 font-mono text-[13px] leading-relaxed text-neutral-100 placeholder:text-weak focus:outline-none"
              />
              {steerControl}
              {stopControl}
            </div>
            {contextControls}
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="shrink-0 select-text border-t border-edge bg-panel px-4 py-3">
      {evidenceBanner}
      {imageStrip}
      <div className="flex items-start gap-2">
        <textarea
          ref={inputRef}
          rows={1}
          disabled={inputDisabled}
          maxLength={8000}
          value={input}
          onChange={(e) => onInputChange(e.target.value)}
          onKeyDown={onKeyDown}
          onPaste={handlePaste}
          placeholder={placeholder}
          aria-label="Agent 输入"
          className="min-w-0 flex-1 resize-none rounded-md border border-edge bg-raised px-3 py-2 text-sm text-neutral-200 placeholder:text-weak focus:outline-none"
        />
        {steerControl}
      </div>
      {contextControls}
    </div>
  );
}
