package com.yudhis.mikrokas

import android.app.Activity
import android.content.Intent
import android.net.Uri
import androidx.core.content.FileProvider
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin
import java.io.File

// Kontrak: dipanggil dari Rust (pdf_plugin.rs) lewat plugin "pdf-opener",
// command "openPdf" dengan arg { "path": "<absolute path di cache dir>" }.
@InvokeArg
class OpenPdfArgs {
    lateinit var path: String
}

@TauriPlugin
class PdfOpenerPlugin(private val activity: Activity) : Plugin(activity) {
    @Command
    fun openPdf(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(OpenPdfArgs::class.java)
            val file = File(args.path)
            if (!file.exists()) {
                invoke.reject("File tidak ditemukan: ${args.path}")
                return
            }

            // Authority wajib sama dengan AndroidManifest: ${applicationId}.fileprovider
            val uri: Uri =
                FileProvider.getUriForFile(
                    activity.applicationContext,
                    "${activity.packageName}.fileprovider",
                    file,
                )

            val intent =
                Intent(Intent.ACTION_VIEW).apply {
                    setDataAndType(uri, "application/pdf")
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
            activity.applicationContext.startActivity(intent)
            invoke.resolve()
        } catch (ex: Exception) {
            invoke.reject(ex.message)
        }
    }
}
