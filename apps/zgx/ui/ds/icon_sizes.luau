-- The icon sizes, one scale for the whole app: `sm`, `md` and `lg` are the
-- icon beside a control's text at that size. (No `ui` here: an Icon also
-- loads where there is none.)

export type Name = "micro" | "xxs" | "xs" | "sm" | "md" | "lg" | "xl" | "xxl"

return { micro = 10, xxs = 11, xs = 12, sm = 14, md = 16, lg = 18, xl = 20, xxl = 24 } :: { [Name]: number }
