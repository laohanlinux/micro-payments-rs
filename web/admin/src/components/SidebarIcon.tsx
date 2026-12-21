import type { ReactNode } from 'react';

export type SidebarIconName =
  | 'review'
  | 'transfers'
  | 'users'
  | 'audit'
  | 'search'
  | 'collapse'
  | 'expand'
  | 'logout';

const PATHS: Record<SidebarIconName, ReactNode> = {
  review: (
    <>
      <path d="M12 3.5 19 6.5v5.1c0 4.4-2.8 7.6-7 8.9-4.2-1.3-7-4.5-7-8.9V6.5L12 3.5Z" />
      <path d="m8.7 12 2.2 2.2 4.4-4.6" />
    </>
  ),
  transfers: (
    <>
      <path d="M4 9h15" />
      <path d="m16 6 3 3-3 3" />
      <path d="M20 15H5" />
      <path d="m8 12-3 3 3 3" />
    </>
  ),
  users: (
    <>
      <path d="M16 20v-1.5a4 4 0 0 0-4-4H7a4 4 0 0 0-4 4V20" />
      <circle cx="9.5" cy="7.5" r="3.5" />
      <path d="M17 4.5a3.5 3.5 0 0 1 0 6.8" />
      <path d="M21 20v-1.5a4 4 0 0 0-3-3.9" />
    </>
  ),
  audit: (
    <>
      <path d="M6 4h9l3 3v13H6z" />
      <path d="M15 4v3h3" />
      <path d="M9 11h6M9 15h6M9 19h4" />
    </>
  ),
  search: (
    <>
      <circle cx="11" cy="11" r="6.5" />
      <path d="m16 16 4 4" />
    </>
  ),
  collapse: (
    <>
      <path d="M5 4h14v16H5z" />
      <path d="M9.5 4v16" />
      <path d="m15 9-3 3 3 3" />
    </>
  ),
  expand: (
    <>
      <path d="M5 4h14v16H5z" />
      <path d="M9.5 4v16" />
      <path d="m13 9 3 3-3 3" />
    </>
  ),
  logout: (
    <>
      <path d="M10 5H5v14h5" />
      <path d="M14 8l4 4-4 4" />
      <path d="M8 12h10" />
    </>
  ),
};

export default function SidebarIcon({
  name,
  className = 'icon',
}: {
  name: SidebarIconName;
  className?: string;
}) {
  return (
    <svg
      className={className}
      viewBox="0 0 24 24"
      width="18"
      height="18"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {PATHS[name]}
    </svg>
  );
}
