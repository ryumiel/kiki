/** DOM-only adapters: browser/native checks separately exercise real Ionic. */
import {
  type ButtonHTMLAttributes,
  forwardRef,
  type HTMLAttributes,
  type ReactNode,
  useImperativeHandle,
  useRef,
} from "react";

type Props = HTMLAttributes<HTMLDivElement> & { children?: ReactNode };
const Box = ({ children, className }: Props) => (
  <div className={className}>{children}</div>
);
export const IonApp = Box,
  IonPage = Box,
  IonHeader = Box,
  IonToolbar = Box,
  IonTitle = Box,
  IonButtons = Box,
  IonFooter = Box,
  IonList = Box,
  IonItem = Box;
export const IonBadge = ({ children, ...props }: Props) => (
  <span {...props}>{children}</span>
);
export const IonButton = ({
  fill: _fill,
  size: _size,
  expand: _expand,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  fill?: string;
  size?: string;
  expand?: string;
}) => <button type="button" {...props} />;
export const IonModal = ({
  isOpen,
  children,
  "aria-label": label,
}: {
  isOpen: boolean;
  children: ReactNode;
  "aria-label"?: string;
}) =>
  isOpen ? (
    <section role="dialog" aria-label={label}>
      {children}
    </section>
  ) : null;
export const IonContent = forwardRef<
  unknown,
  Props & { scrollEvents?: boolean; onIonScroll?: () => void }
>(({ onIonScroll, scrollEvents: _events, children, ...props }, ref) => {
  const el = useRef<HTMLDivElement>(null);
  useImperativeHandle(ref, () => ({
    getScrollElement: async () => {
      if (!el.current) throw new Error("Missing scroll fixture");
      return el.current;
    },
  }));
  return (
    <div {...props} ref={el} onScroll={onIonScroll}>
      {children}
    </div>
  );
});
export const IonSelect = ({
  label,
  value,
  disabled,
  onIonChange,
  children,
}: {
  label: string;
  value: string;
  disabled: boolean;
  onIonChange: (event: { detail: { value: string } }) => void;
  children: ReactNode;
}) => (
  <label>
    {label}
    <select
      value={value}
      disabled={disabled}
      onChange={(e) => onIonChange({ detail: { value: e.target.value } })}
    >
      {children}
    </select>
  </label>
);
export const IonSelectOption = ({
  children,
  value,
  disabled,
}: {
  children: ReactNode;
  value: string;
  disabled?: boolean;
}) => (
  <option value={value} disabled={disabled}>
    {children}
  </option>
);
export const setupIonicReact = () => {};
