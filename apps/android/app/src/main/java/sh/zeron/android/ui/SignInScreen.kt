package sh.zeron.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import sh.zeron.android.core.AppModel
import uniffi.zeron_core.DirectConnection

@Composable
fun SignInScreen(model: AppModel) {
    val scope = rememberCoroutineScope()
    val error by model.signInError.collectAsState()
    var endpoint by remember { mutableStateOf("") }
    var token by remember { mutableStateOf("") }
    var certificate by remember { mutableStateOf("") }
    var fingerprint by remember { mutableStateOf("") }
    var customCertificate by remember { mutableStateOf(false) }
    var connecting by remember { mutableStateOf(false) }
    Column(
        Modifier.fillMaxSize().safeDrawingPadding().verticalScroll(rememberScrollState())
            .padding(horizontal = 28.dp, vertical = 24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Connect to Zeron", style = MaterialTheme.typography.headlineLarge)
        OutlinedTextField(
            endpoint, { endpoint = it }, Modifier.fillMaxWidth(),
            label = { Text("Host address") }, placeholder = { Text("wss://host:27655") },
            singleLine = true, enabled = !connecting,
        )
        OutlinedTextField(
            token, { token = it }, Modifier.fillMaxWidth(),
            label = { Text("Access token") }, visualTransformation = PasswordVisualTransformation(),
            singleLine = true, enabled = !connecting,
        )
        TextButton(onClick = { customCertificate = !customCertificate }, enabled = !connecting) {
            Text(if (customCertificate) "Use public certificate authorities" else "Use a private certificate")
        }
        if (customCertificate) {
            OutlinedTextField(
                certificate, { certificate = it }, Modifier.fillMaxWidth(),
                label = { Text("TLS certificate (PEM)") }, minLines = 3, maxLines = 6, enabled = !connecting,
            )
            OutlinedTextField(
                fingerprint, { fingerprint = it }, Modifier.fillMaxWidth(),
                label = { Text("Confirmed SHA-256 fingerprint") }, singleLine = true, enabled = !connecting,
            )
        }
        Button(
            enabled = !connecting && endpoint.isNotBlank() && token.isNotBlank()
                && (!customCertificate || (certificate.isNotBlank() && fingerprint.isNotBlank())),
            onClick = {
                connecting = true
                scope.launch {
                    try {
                        model.connect(DirectConnection(
                            endpoint.trim(), token.trim(), certificate.trim().takeIf { customCertificate },
                            fingerprint.trim().takeIf { customCertificate },
                        ))
                    } finally {
                        connecting = false
                    }
                }
            },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(if (connecting) "Connecting…" else "Connect")
        }
        TextButton(onClick = model::startDemo, enabled = !connecting) { Text("Explore the demo") }
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    }
}
