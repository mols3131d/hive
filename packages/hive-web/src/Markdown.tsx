import { createCjkPlugin } from "@streamdown/cjk";
import { type ReactNode, useEffect, useState } from "react";
import { Streamdown, type StreamdownProps } from "streamdown";

const cjk = createCjkPlugin({ singleTilde: false });
const loadCode = () => import("@streamdown/code").then(({ code }) => code);
const loadMermaid = () =>
  import("@streamdown/mermaid").then(({ mermaid }) => mermaid);
const loadMath = () =>
  Promise.all([
    import("@streamdown/math"),
    import("katex/dist/katex.min.css"),
  ]).then(([{ math }]) => math);
const mermaidConfig = {
  config: {
    securityLevel: "strict" as const,
    htmlLabels: false,
    theme: "neutral" as const,
    fontFamily:
      '"Segoe UI", "Noto Sans KR Variable", "Noto Sans SC Variable", "Noto Sans JP Variable", sans-serif',
  },
  errorComponent: ({ chart }: { chart: string }) => (
    <div>
      <p>
        다이어그램을 표시할 수 없습니다. 아래에서 원문을 확인할 수 있습니다.
      </p>
      <pre>
        <code>{chart}</code>
      </pre>
    </div>
  ),
};
const markdownComponents = {
  img: () => null,
  strong: ({ children }: { children?: ReactNode }) => (
    <strong>{children}</strong>
  ),
};

function useOptionalPlugin<T>(needed: boolean, load: () => Promise<T>) {
  const [plugin, setPlugin] = useState<T>();
  useEffect(() => {
    if (!needed) return;
    let active = true;
    load().then(
      (value) => {
        if (active) setPlugin(() => value);
      },
      () => {
        // Keep the source readable when an optional render chunk fails.
      },
    );
    return () => {
      active = false;
    };
  }, [needed, load]);
  return needed ? plugin : undefined;
}

export default function Markdown({ body }: { body: string }) {
  const languages = [...body.matchAll(/(?:`{3,}|~{3,})[ \t]*([^\s`~]+)/g)].map(
    ([, language]) => language.toLowerCase(),
  );
  const code = useOptionalPlugin(
    languages.some(
      (lang) => !["text", "txt", "plaintext", "mermaid"].includes(lang),
    ),
    loadCode,
  );
  const math = useOptionalPlugin(body.includes("$$"), loadMath);
  const mermaid = useOptionalPlugin(languages.includes("mermaid"), loadMermaid);
  return (
    <div className="markdown">
      <Streamdown
        mode="static"
        parseIncompleteMarkdown={false}
        plugins={
          { cjk, code, math, mermaid } satisfies StreamdownProps["plugins"]
        }
        mermaid={mermaidConfig}
        components={markdownComponents}
        skipHtml
        controls={{
          code: { copy: true, download: false },
          table: false,
          mermaid: {
            copy: false,
            download: false,
            fullscreen: false,
            panZoom: false,
          },
          image: false,
        }}
        translations={{ copyCode: "코드 복사" }}
        urlTransform={(url) => (url.startsWith("https://") ? url : "")}
      >
        {body}
      </Streamdown>
    </div>
  );
}
