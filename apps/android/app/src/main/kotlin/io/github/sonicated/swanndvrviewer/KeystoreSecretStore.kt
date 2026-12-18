package io.github.sonicated.swanndvrviewer

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.util.AtomicFile
import io.github.sonicated.swanndvrviewer.core.SecretStore
import io.github.sonicated.swanndvrviewer.core.SecretStoreException
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.MessageDigest
import java.security.ProviderException
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal class KeystoreSecretStore(
    private val context: Context,
    private val directory: File = File(context.noBackupFilesDir, "credentials"),
    private val keyAlias: String = "swann_dvr_viewer_password_v1",
) : SecretStore {
    @Synchronized
    override fun get(account: String): String? {
        val file = credentialFile(account)
        val encoded = try {
            file.readFully()
        } catch (_: FileNotFoundException) {
            if (file.baseFile.exists()) throw SecretStoreException.Failed("Cannot read saved password")
            return null
        } catch (_: IOException) {
            throw SecretStoreException.Failed("Cannot read saved password")
        }
        if (encoded.size < 1 + IV_BYTES + TAG_BYTES || encoded[0] != FORMAT_VERSION) {
            discard(file)
            throw SecretStoreException.Unavailable("Saved password data is invalid")
        }

        val keystore = loadKeystore()
        val key = try {
            keystore.getKey(keyAlias, null) as? SecretKey
        } catch (_: GeneralSecurityException) {
            throw SecretStoreException.Unavailable("Saved password key is unavailable")
        } catch (_: ProviderException) {
            throw SecretStoreException.Unavailable("Saved password key is unavailable")
        }
        if (key == null) {
            discard(file)
            throw SecretStoreException.Unavailable("Saved password key is missing")
        }

        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, encoded, 1, IV_BYTES))
            cipher.updateAAD(account.toByteArray(Charsets.UTF_8))
            cipher.doFinal(encoded, 1 + IV_BYTES, encoded.size - 1 - IV_BYTES)
                .toString(Charsets.UTF_8)
        } catch (_: KeyPermanentlyInvalidatedException) {
            try {
                keystore.deleteEntry(keyAlias)
            } catch (_: GeneralSecurityException) {
                throw SecretStoreException.Unavailable("Saved password key is invalidated")
            }
            discard(file)
            throw SecretStoreException.Unavailable("Saved password key is invalidated")
        } catch (_: AEADBadTagException) {
            discard(file)
            throw SecretStoreException.Unavailable("Saved password cannot be decrypted")
        } catch (_: GeneralSecurityException) {
            discard(file)
            throw SecretStoreException.Unavailable("Saved password cannot be decrypted")
        } catch (_: ProviderException) {
            throw SecretStoreException.Unavailable("Saved password key is unavailable")
        }
    }

    @Synchronized
    override fun set(account: String, secret: String) {
        try {
            if (!directory.isDirectory && !directory.mkdirs()) {
                throw SecretStoreException.Failed("Cannot create credential directory")
            }
            val keystore = loadKeystore()
            val key = (keystore.getKey(keyAlias, null) as? SecretKey) ?: generateKey()
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, key)
            if (cipher.iv.size != IV_BYTES) {
                throw SecretStoreException.Unavailable("Saved password encryption is unavailable")
            }
            cipher.updateAAD(account.toByteArray(Charsets.UTF_8))
            val plaintext = secret.toByteArray(Charsets.UTF_8)
            val ciphertext = try {
                cipher.doFinal(plaintext)
            } finally {
                plaintext.fill(0)
            }
            val file = credentialFile(account)
            val stream = file.startWrite()
            try {
                stream.write(byteArrayOf(FORMAT_VERSION))
                stream.write(cipher.iv)
                stream.write(ciphertext)
                file.finishWrite(stream)
            } catch (e: IOException) {
                file.failWrite(stream)
                throw e
            }
        } catch (_: GeneralSecurityException) {
            throw SecretStoreException.Unavailable("Cannot use the saved password key")
        } catch (_: IOException) {
            throw SecretStoreException.Failed("Cannot save the password")
        } catch (_: ProviderException) {
            throw SecretStoreException.Unavailable("Cannot use the saved password key")
        }
    }

    @Synchronized
    override fun delete(account: String) {
        discard(credentialFile(account))
    }

    private fun credentialFile(account: String): AtomicFile {
        val digest = MessageDigest.getInstance("SHA-256").digest(account.toByteArray(Charsets.UTF_8))
        val name = digest.joinToString("") { "%02x".format(it.toInt() and 0xff) }
        return AtomicFile(File(directory, name))
    }

    private fun loadKeystore(): KeyStore = try {
        KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    } catch (_: GeneralSecurityException) {
        throw SecretStoreException.Unavailable("Android Keystore is unavailable")
    } catch (_: IOException) {
        throw SecretStoreException.Unavailable("Android Keystore is unavailable")
    } catch (_: ProviderException) {
        throw SecretStoreException.Unavailable("Android Keystore is unavailable")
    }

    private fun generateKey(): SecretKey {
        val supportsStrongBox = Build.VERSION.SDK_INT >= Build.VERSION_CODES.P &&
            context.packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)
        if (supportsStrongBox) {
            try {
                return generateKey(strongBox = true)
            } catch (_: StrongBoxUnavailableException) {
                // StrongBox may be advertised but temporarily unable to create a key.
            }
        }
        return generateKey(strongBox = false)
    }

    private fun generateKey(strongBox: Boolean): SecretKey {
        val builder = KeyGenParameterSpec.Builder(
            keyAlias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && strongBox) {
            builder.setIsStrongBoxBacked(true)
        }
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
            init(builder.build())
            generateKey()
        }
    }

    private fun discard(file: AtomicFile) {
        file.delete()
        val base = file.baseFile
        if (base.exists() || File("${base.path}.bak").exists() || File("${base.path}.new").exists()) {
            throw SecretStoreException.Failed("Cannot remove the saved password")
        }
    }

    private companion object {
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val IV_BYTES = 12
        const val TAG_BITS = 128
        const val TAG_BYTES = TAG_BITS / 8
        const val FORMAT_VERSION: Byte = 1
    }
}
