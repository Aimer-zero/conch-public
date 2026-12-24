// Conch 品牌 logo：旋转的海螺线稿，沿用设计稿的弯曲轮廓。
interface Props {
  size?: number;
  className?: string;
  strokeWidth?: number;
}

export function ConchLogo({ size = 18, className, strokeWidth = 1.7 }: Props) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={strokeWidth}
      strokeLinecap="round"
      strokeLinejoin="round"
      className={className}
      aria-hidden="true"
    >
      {[0, 72, 144, 216, 288].map((angle) => (
        <path
          key={angle}
          transform={`rotate(${angle} 12 12)`}
          d="M10.2 3.2C12.8 1.3 16.8 2.5 17.6 5.5C18.2 7.6 16.9 9.4 15.1 10.5L12 12.4M14.4 5.8L11.5 7.6"
        />
      ))}
    </svg>
  );
}
