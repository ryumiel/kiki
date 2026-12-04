import AVFoundation
import UIKit
import VisionKit

typealias RioPairingReply = @convention(c) (UnsafeMutableRawPointer, UnsafePointer<UInt8>?, Int) -> Void
typealias RioScanValidator = @convention(c) (UnsafePointer<UInt8>?, Int) -> Bool

@_cdecl("kiki_rio_pairing_prompt")
func rioPairingPrompt(
    _ context: UnsafeMutableRawPointer,
    _ reply: @escaping RioPairingReply,
    _ validateScan: @escaping RioScanValidator
) {
    let handle = UInt(bitPattern: context)
    DispatchQueue.main.async {
        guard let context = UnsafeMutableRawPointer(bitPattern: handle) else { return }
        let presenter = UIApplication.shared.connectedScenes.compactMap { scene in
            guard scene.activationState == .foregroundActive else { return nil as UIViewController? }
            return (scene as? UIWindowScene)?.keyWindow?.rootViewController
        }.first
        guard let presenter, presenter.presentedViewController == nil, RioPairingInput.active == nil else {
            reply(context, nil, 0)
            return
        }
        let input = RioPairingInput(validateScan: validateScan) { code in
            var bytes = Array((code ?? "").utf8)
            bytes.withUnsafeBufferPointer { reply(context, $0.baseAddress, $0.count) }
            bytes.withUnsafeMutableBufferPointer { $0.initialize(repeating: 0) }
        }
        RioPairingInput.active = input
        input.present(from: presenter)
    }
}

@MainActor
private final class RioPairingInput: NSObject, DataScannerViewControllerDelegate {
    static var active: RioPairingInput?

    private let navigation = UINavigationController()
    private let manual = UIViewController()
    private let field = UITextField()
    private let instructions = UILabel()
    private let scanButton = UIButton(type: .system)
    private let validateScan: RioScanValidator
    private var complete: ((String?) -> Void)?
    private var scanner: DataScannerViewController?
    private var permissionGranted = false

    init(validateScan: @escaping RioScanValidator, complete: @escaping (String?) -> Void) {
        self.validateScan = validateScan
        self.complete = complete
    }

    func present(from presenter: UIViewController) {
        manual.title = "Pair with Rio"
        manual.view.backgroundColor = .systemBackground
        manual.navigationItem.leftBarButtonItem = UIBarButtonItem(
            barButtonSystemItem: .cancel, target: self, action: #selector(cancel)
        )
        manual.navigationItem.rightBarButtonItem = UIBarButtonItem(
            title: "Pair", style: .done, target: self, action: #selector(submitManual)
        )

        instructions.text = "Scan the invitation QR code or enter the one-time code shown on the Rio host."
        instructions.font = .preferredFont(forTextStyle: .body)
        instructions.adjustsFontForContentSizeCategory = true
        instructions.numberOfLines = 0
        field.borderStyle = .roundedRect
        field.isSecureTextEntry = true
        field.autocapitalizationType = .none
        field.autocorrectionType = .no
        field.placeholder = "XXXX-XXXX"
        field.accessibilityLabel = "Rio pairing code"
        scanButton.setTitle("Scan QR code", for: .normal)
        scanButton.addTarget(self, action: #selector(requestScan), for: .touchUpInside)

        let stack = UIStackView(arrangedSubviews: [instructions, field, scanButton])
        stack.axis = .vertical
        stack.spacing = 16
        stack.translatesAutoresizingMaskIntoConstraints = false
        manual.view.addSubview(stack)
        let safe = manual.view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: safe.topAnchor, constant: 24),
            stack.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: 24),
            stack.trailingAnchor.constraint(equalTo: safe.trailingAnchor, constant: -24),
            scanButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 44),
        ])
        navigation.setViewControllers([manual], animated: false)
        navigation.modalPresentationStyle = .fullScreen
        let notifications = NotificationCenter.default
        notifications.addObserver(self, selector: #selector(becameActive(_:)), name: UIApplication.didBecomeActiveNotification, object: nil)
        notifications.addObserver(self, selector: #selector(resigningActive(_:)), name: UIApplication.willResignActiveNotification, object: nil)
        notifications.addObserver(self, selector: #selector(enteredBackground(_:)), name: UIApplication.didEnterBackgroundNotification, object: nil)
        if let scene = presenter.viewIfLoaded?.window?.windowScene {
            notifications.addObserver(self, selector: #selector(becameActive(_:)), name: UIScene.didActivateNotification, object: scene)
            notifications.addObserver(self, selector: #selector(resigningActive(_:)), name: UIScene.willDeactivateNotification, object: scene)
            notifications.addObserver(self, selector: #selector(enteredBackground(_:)), name: UIScene.didEnterBackgroundNotification, object: scene)
        }
        presenter.present(navigation, animated: true)
    }

    @objc private func requestScan() {
        guard complete != nil, scanner == nil else { return }
        field.resignFirstResponder()
        guard DataScannerViewController.isSupported else {
            showManual("Camera scanning is unavailable. Enter the one-time code.")
            return
        }
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            permissionGranted = true
            startAuthorizedScan()
        case .notDetermined:
            scanButton.isEnabled = false
            Task { @MainActor [weak self] in
                let granted = await AVCaptureDevice.requestAccess(for: .video)
                guard let self, self.complete != nil else { return }
                if granted {
                    self.permissionGranted = true
                    self.startAuthorizedScan()
                } else {
                    self.showManual("Camera access was denied. Enter the one-time code.")
                }
            }
        case .denied, .restricted:
            showManual("Camera access is unavailable. Enter the one-time code.")
        @unknown default:
            showManual("Camera scanning is unavailable. Enter the one-time code.")
        }
    }

    private var isForeground: Bool {
        navigation.viewIfLoaded?.window?.windowScene?.activationState == .foregroundActive
    }

    @objc private func becameActive(_ notification: Notification) {
        startAuthorizedScan()
    }

    private func startAuthorizedScan() {
        guard permissionGranted, isForeground, complete != nil else { return }
        permissionGranted = false
        guard DataScannerViewController.isAvailable else {
            showManual("Camera scanning is unavailable. Enter the one-time code.")
            return
        }
        let controller = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])],
            qualityLevel: .balanced,
            recognizesMultipleItems: false,
            isHighlightingEnabled: false
        )
        controller.title = "Scan Rio invitation"
        controller.navigationItem.hidesBackButton = true
        controller.navigationItem.leftBarButtonItem = UIBarButtonItem(
            title: "Use manual code", style: .plain, target: self, action: #selector(cancelScan)
        )
        controller.delegate = self
        scanner = controller
        navigation.interactivePopGestureRecognizer?.isEnabled = false
        navigation.pushViewController(controller, animated: false)
        do {
            try controller.startScanning()
        } catch {
            showManual("Camera scanning is unavailable. Enter the one-time code.")
        }
    }

    func dataScanner(_ controller: DataScannerViewController, didAdd addedItems: [RecognizedItem], allItems: [RecognizedItem]) {
        guard scanner === controller, isForeground else { return }
        for item in addedItems {
            guard case .barcode(let barcode) = item, let code = barcode.payloadStringValue else { continue }
            guard code.utf8.count == 9 else { continue }
            var bytes = Array(code.utf8)
            let valid = bytes.withUnsafeBufferPointer { validateScan($0.baseAddress, $0.count) }
            bytes.withUnsafeMutableBufferPointer { $0.initialize(repeating: 0) }
            if valid {
                finish(code)
                return
            }
        }
        controller.navigationItem.prompt = "Scan the QR code shown on the Rio host."
    }

    func dataScanner(_ controller: DataScannerViewController, becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable) {
        guard scanner === controller else { return }
        showManual("Camera scanning ended. Enter the one-time code.")
    }

    private func stopScanner() {
        scanner?.delegate = nil
        scanner?.stopScanning()
        scanner = nil
    }

    private func showManual(_ message: String) {
        stopScanner()
        if navigation.topViewController !== manual {
            navigation.popToRootViewController(animated: false)
        }
        scanButton.isEnabled = true
        instructions.text = message
    }

    @objc private func cancelScan() {
        showManual("Enter the one-time code shown on the Rio host.")
    }

    @objc private func resigningActive(_ notification: Notification) {
        if scanner != nil { cancelScan() }
    }

    @objc private func enteredBackground(_ notification: Notification) {
        cancel()
    }

    @objc private func submitManual() {
        finish(field.text)
    }

    @objc private func cancel() {
        finish(nil)
    }

    private func finish(_ code: String?) {
        guard let reply = complete else { return }
        complete = nil
        stopScanner()
        NotificationCenter.default.removeObserver(self)
        field.text = nil
        reply(isForeground ? code : nil)
        navigation.dismiss(animated: true) {
            RioPairingInput.active = nil
        }
    }
}
