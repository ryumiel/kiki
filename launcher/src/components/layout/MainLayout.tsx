import React from 'react';

interface MainLayoutProps {
  header: React.ReactNode;
  sidebar: React.ReactNode;
  footer: React.ReactNode;
  children: React.ReactNode;
}

export const MainLayout: React.FC<MainLayoutProps> = ({ header, sidebar, footer, children }) => {
  return (
    <div className="app-layout">
      {header}
      <div className="app-body">
        {sidebar}
        <main className="app-content">
          {children}
        </main>
      </div>
      {footer}
    </div>
  );
};
