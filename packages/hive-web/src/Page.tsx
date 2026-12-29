import { ArrowLeft } from "lucide-react";
import type { ReactNode } from "react";

export function Page({
  title,
  children,
  actions,
  back,
}: {
  title: string;
  children: ReactNode;
  actions?: ReactNode;
  back?: string;
}) {
  return (
    <>
      {back && (
        <a className="back" href={back}>
          <ArrowLeft size={16} /> 돌아가기
        </a>
      )}
      <header className="page-heading">
        <h1 tabIndex={-1} id="page-title">
          {title}
        </h1>
        {actions && <div className="heading-actions">{actions}</div>}
      </header>
      {children}
    </>
  );
}
