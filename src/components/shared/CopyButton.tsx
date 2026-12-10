import { useTranslation } from "@/contexts/LocaleContext";
import { useState, useCallback } from "react";
import { Button } from "@/components/ui/button";
import { Check, Copy } from "lucide-react";
import { cn } from "@/lib/utils";

export function CopyButton({
  text,
  className,
  label,
}: {
  text: string;
  className?: string;
  label?: string;
}) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);

  const handleCopy = useCallback(async () => {
    await navigator.clipboard.writeText(text);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  }, [text]);

  return (
    <Button
      variant={label ? "outline" : "ghost"}
      size={label ? "sm" : "icon"}
      onClick={handleCopy}
      aria-label={t(copied ? "Copied" : "Copy")}
      className={cn("h-8", label ? "gap-1.5 px-2" : "w-8", className)}
    >
      {copied ? (
        <Check className="h-[18px] w-[18px] text-success-muted" />
      ) : (
        <Copy className="h-[18px] w-[18px]" />
      )}
      {label && <span>{copied ? t("Copied") : label}</span>}
    </Button>
  );
}
