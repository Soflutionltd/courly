package com.soflution.courly_mobile

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.provider.ContactsContract
import android.provider.ContactsContract.CommonDataKinds.Email
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import kotlin.concurrent.thread

private const val PICK_EMAIL = 0x4345

class MainActivity : FlutterActivity() {
    private var contactsChannel: MethodChannel? = null
    private var pendingEmail: MethodChannel.Result? = null

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        contactsChannel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "courly/contacts")
        contactsChannel?.setMethodCallHandler { call, result ->
            when {
                call.method != "pickEmail" -> result.notImplemented()
                pendingEmail != null -> result.error("busy", null, null)
                else -> pickEmail(result)
            }
        }
    }

    private fun pickEmail(result: MethodChannel.Result) {
        pendingEmail = result
        val intent = Intent(Intent.ACTION_PICK).setType(Email.CONTENT_TYPE)
        try {
            startActivityForResult(intent, PICK_EMAIL)
        } catch (_: ActivityNotFoundException) {
            finishPick(error = "unavailable")
        } catch (_: SecurityException) {
            finishPick(error = "unavailable")
        }
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode != PICK_EMAIL || pendingEmail == null) {
            super.onActivityResult(requestCode, resultCode, data)
            return
        }
        if (resultCode == Activity.RESULT_CANCELED) {
            finishPick()
            return
        }
        val uri = data?.data
        if (resultCode != Activity.RESULT_OK || uri == null ||
            uri.scheme != "content" || uri.authority != ContactsContract.AUTHORITY
        ) {
            finishPick(error = "invalid_email")
            return
        }

        thread(name = "CourlyEmailPicker") {
            try {
                val email = contentResolver.query(uri, arrayOf(Email.ADDRESS), null, null, null)
                    ?.use { cursor ->
                        if (cursor.moveToFirst()) cursor.getString(0)?.trim() else null
                    }
                runOnUiThread {
                    if (email.isNullOrEmpty()) finishPick(error = "invalid_email")
                    else finishPick(email)
                }
            } catch (_: RuntimeException) {
                runOnUiThread { finishPick(error = "unavailable") }
            }
        }
    }

    private fun finishPick(email: String? = null, error: String? = null) {
        val result = pendingEmail ?: return
        pendingEmail = null
        if (error == null) result.success(email) else result.error(error, null, null)
    }

    override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
        contactsChannel?.setMethodCallHandler(null)
        contactsChannel = null
        finishPick()
        super.cleanUpFlutterEngine(flutterEngine)
    }
}
