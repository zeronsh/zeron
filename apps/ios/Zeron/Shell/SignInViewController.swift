import UIKit

final class SignInViewController: UIViewController {
    private let app: AppModel
    private let address = UITextField()
    private let token = UITextField()
    private let certificate = UITextView()
    private let fingerprint = UITextField()
    private let privateCertificate = UISwitch()

    init(app: AppModel) {
        self.app = app
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        let title = UILabel()
        title.text = "Connect to Zeron"
        title.font = Fonts.ui(.sansSemibold, 30)
        title.textColor = Palette.text
        title.numberOfLines = 0

        configure(address, "Host address", example: "wss://host:27655")
        address.keyboardType = .URL
        configure(token, "Access token")
        token.isSecureTextEntry = true
        configure(fingerprint, "Confirmed SHA-256 fingerprint")
        certificate.accessibilityLabel = "TLS certificate (PEM)"
        certificate.font = .monospacedSystemFont(ofSize: 13, weight: .regular)
        certificate.layer.cornerRadius = 6
        certificate.layer.borderWidth = 1
        certificate.layer.borderColor = UIColor.separator.cgColor
        certificate.heightAnchor.constraint(equalToConstant: 105).isActive = true

        let custom = UILabel()
        custom.text = "Use a private certificate"
        custom.numberOfLines = 0
        privateCertificate.accessibilityLabel = custom.text
        let option = UIStackView(arrangedSubviews: [custom, privateCertificate])
        option.distribution = .equalSpacing
        option.alignment = .center
        let certificateTitle = UILabel()
        certificateTitle.text = "TLS certificate (PEM)"
        let trust = UIStackView(arrangedSubviews: [certificateTitle, certificate, fingerprint])
        trust.axis = .vertical
        trust.spacing = 8
        trust.isHidden = true
        privateCertificate.addAction(UIAction { [weak self, weak trust] _ in
            trust?.isHidden = self?.privateCertificate.isOn != true
        }, for: .valueChanged)

        let connect = CloudUI.primaryButton("Connect") { [weak self] in self?.connect() }
        connect.accessibilityIdentifier = "connect-host"
        let form = UIStackView(arrangedSubviews: [title, address, token, option, trust, connect])
        form.axis = .vertical
        form.spacing = 16
        let scroll = UIScrollView()
        scroll.translatesAutoresizingMaskIntoConstraints = false
        form.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(scroll)
        scroll.addSubview(form)
        let guide = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            scroll.leadingAnchor.constraint(equalTo: guide.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: guide.trailingAnchor),
            scroll.topAnchor.constraint(equalTo: guide.topAnchor),
            scroll.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
            form.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor, constant: 24),
            form.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor, constant: -24),
            form.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor, constant: 32),
            form.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor, constant: -24),
            form.widthAnchor.constraint(equalTo: scroll.frameLayoutGuide.widthAnchor, constant: -48),
        ])
    }

    private func configure(_ field: UITextField, _ label: String, example: String? = nil) {
        field.placeholder = example ?? label
        field.accessibilityLabel = label
        field.borderStyle = .roundedRect
        field.autocapitalizationType = .none
        field.autocorrectionType = .no
    }

    private func connect() {
        let trim = CharacterSet.whitespacesAndNewlines
        let connection = DirectConnection(
            endpoint: (address.text ?? "").trimmingCharacters(in: trim),
            token: (token.text ?? "").trimmingCharacters(in: trim),
            certificate: privateCertificate.isOn ? certificate.text.trimmingCharacters(in: trim) : nil,
            fingerprint: privateCertificate.isOn ? (fingerprint.text ?? "").trimmingCharacters(in: trim) : nil
        )
        view.endEditing(true)
        view.isUserInteractionEnabled = false
        Task { [weak self] in
            guard let self else { return }
            defer { view.isUserInteractionEnabled = true }
            do {
                try await app.connect(connection)
            } catch {
                let alert = UIAlertController(title: "Couldn't connect", message: error.localizedDescription, preferredStyle: .alert)
                alert.addAction(UIAlertAction(title: "OK", style: .default))
                present(alert, animated: true)
            }
        }
    }
}
