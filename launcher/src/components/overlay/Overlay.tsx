import { useState, useEffect } from 'react';
import './Overlay.css';

interface OverlayProps {
  message: string;
  duration?: number;
  timestamp?: number;
}

export const Overlay = ({ message, duration = 3000, timestamp }: OverlayProps) => {
  const [isVisible, setIsVisible] = useState(false);

  useEffect(() => {
    if (!message) return;

    setIsVisible(true);

    const timer = setTimeout(() => {
      setIsVisible(false);
    }, duration);

    return () => clearTimeout(timer);
  }, [message, timestamp, duration]);

  return (
    <div className={`overlay-container ${isVisible ? 'visible' : ''}`}>
      <div className="overlay-content">
        <span className="overlay-text">{message}</span>
      </div>
    </div>
  );
};
