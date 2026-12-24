export function AksIcon({ size = 16, className = "" }: { size?: number; className?: string }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className={className} aria-hidden="true">
      <path d="M8.4 3.5h5.3L8 20.5H2.5L8.4 3.5Z" fill="currentColor" opacity=".72" />
      <path d="M13.7 3.5h4l5 17H12.4l-3.2-4h7.7L13.7 3.5Z" fill="currentColor" />
    </svg>
  );
}

export function KubeClusterIcon({ size = 16, className = "" }: { size?: number; className?: string }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.65"
      strokeLinecap="round"
      strokeLinejoin="round"
      className={className}
      aria-hidden="true"
    >
      <path d="m12 2 8 4.5 2 8.5-5.5 6.8h-9L2 15l2-8.5L12 2Z" />
      <circle cx="12" cy="12" r="4.4" />
      <path d="M12 5.5v3m0 7v3M6.4 8.8 9 10.3m6 3.4 2.6 1.5m0-6.4L15 10.3m-6 3.4-2.6 1.5" />
    </svg>
  );
}
