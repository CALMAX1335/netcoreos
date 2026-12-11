/** @type {import('tailwindcss').Config} */
export default {
  content: ["./index.html", "./central.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      colors: {
        navy: "#0B1F3A",
        deep: "#071426",
        electric: "#1677FF",
        cyan: "#00C2D7",
        canvas: "#F4F7FB",
        line: "#DCE3ED",
        ink: "#172B4D",
        muted: "#718096",
        success: "#12A150",
        warning: "#E8A317",
        danger: "#D64545",
      },
      fontFamily: {
        sans: [
          "Inter",
          "ui-sans-serif",
          "system-ui",
          "-apple-system",
          "Segoe UI",
          "sans-serif",
        ],
        mono: ["JetBrains Mono", "ui-monospace", "SFMono-Regular", "Menlo", "monospace"],
      },
      borderRadius: {
        card: "12px",
      },
      boxShadow: {
        panel: "0 1px 2px rgba(7,20,38,0.06), 0 8px 24px rgba(7,20,38,0.06)",
      },
    },
  },
  plugins: [],
};
