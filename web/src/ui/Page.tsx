import type { ReactNode } from "react";

export function Page({ title, note, extra, children, wide }: { title: string; note?: string; extra?: ReactNode; children: ReactNode; wide?: boolean }) {
  return (
    <div className="scroll h-full">
      <div className={`mx-auto w-full px-8 pt-9 pb-16 max-sm:px-4 max-sm:pt-6 ${wide ? "max-w-6xl" : "max-w-3xl"}`}>
        <header className="mb-7 flex flex-wrap items-end justify-between gap-x-6 gap-y-3">
          <div>
            <h1 className="text-[1.75rem] leading-tight font-semibold">{title}</h1>
            {note && <p className="mt-1 text-muted-foreground">{note}</p>}
          </div>
          {extra}
        </header>
        {children}
      </div>
    </div>
  );
}
