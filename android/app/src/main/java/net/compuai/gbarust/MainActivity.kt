package net.compuai.gbarust

import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.media.AudioManager
import android.os.Build
import android.os.Bundle
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.provider.OpenableColumns
import android.text.SpannableString
import android.text.Spanned
import android.text.style.ForegroundColorSpan
import android.text.style.RelativeSizeSpan
import android.view.KeyEvent
import android.view.View
import android.view.WindowInsetsController
import android.widget.Button
import android.widget.CheckBox
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import java.io.File
import java.io.FileOutputStream

/**
 * Single-activity host: library screen (ROM picker + recents) and game
 * screen (letterboxed framebuffer + multi-touch controls). Landscape
 * only -- the control layout is designed for thumb reach in landscape.
 */
class MainActivity : ComponentActivity() {

    private lateinit var prefs: SharedPreferences
    private lateinit var input: InputState
    private lateinit var engine: EmulatorEngine

    private lateinit var libraryScreen: View
    private lateinit var gameScreen: View
    private lateinit var screenView: GameScreenView
    private lateinit var pauseOverlay: View
    private lateinit var fpsLabel: TextView
    private lateinit var speedButton: Button
    private lateinit var muteButton: Button
    private lateinit var biosStatus: TextView
    private lateinit var biosToggle: CheckBox
    private lateinit var gameList: LinearLayout
    private lateinit var soundToggle: CheckBox
    private lateinit var vibrationToggle: CheckBox

    private var inGame = false
    private var wasPausedBySystem = false

    private val romsDir: File get() = File(filesDir, "roms").apply { mkdirs() }

    private val romPicker = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val uri = result.data?.data ?: return@registerForActivityResult
        val file = copyUriToFile(uri, romsDir, ".gba") ?: return@registerForActivityResult
        startGame(file.absolutePath)
    }

    private val biosPicker = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val uri = result.data?.data ?: return@registerForActivityResult
        val file = copyUriToFile(uri, filesDir, ".bin") ?: return@registerForActivityResult
        prefs.edit().putString(KEY_BIOS_PATH, file.absolutePath).apply()
        refreshBiosStatus()
        Toast.makeText(this, "BIOS set", Toast.LENGTH_SHORT).show()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)

        prefs = getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        input = InputState()
        engine = EmulatorEngine(
            input = input,
            onFrame = { bmp -> screenView.setFrame(bmp) },
            onFps = { fps -> fpsLabel.text = "%.1f fps".format(fps) },
        )

        libraryScreen = findViewById(R.id.libraryScreen)
        gameScreen = findViewById(R.id.gameScreen)
        screenView = findViewById(R.id.screenView)
        pauseOverlay = findViewById(R.id.pauseOverlay)
        fpsLabel = findViewById(R.id.fpsLabel)
        speedButton = findViewById(R.id.speedButton)
        muteButton = findViewById(R.id.muteButton)
        biosStatus = findViewById(R.id.biosStatus)
        biosToggle = findViewById(R.id.biosToggle)
        gameList = findViewById(R.id.gameList)
        soundToggle = findViewById(R.id.soundToggle)
        vibrationToggle = findViewById(R.id.vibrationToggle)

        styleLibraryTitle()
        bindLibrary()
        bindGameControls()
        bindTopBar()
        bindPauseOverlay()
        ensureBundledBios()
        refreshBiosStatus()
        refreshGameList()
        showLibrary()
    }

    override fun onPause() {
        super.onPause()
        if (inGame && !engine.paused) {
            wasPausedBySystem = true
            pauseGame()
        }
    }

    override fun onDestroy() {
        engine.release()
        super.onDestroy()
    }

    // ------------------------------------------------------------ library

    private fun styleLibraryTitle() {
        val tv = findViewById<TextView>(R.id.libraryTitle)
        val s = SpannableString("CompuAI")
        s.setSpan(ForegroundColorSpan(Color.WHITE), 0, 5, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        s.setSpan(ForegroundColorSpan(0xFF4091FF.toInt()), 5, 7, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        s.setSpan(RelativeSizeSpan(1.0f), 0, 7, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        tv.setTypeface(Typeface.DEFAULT_BOLD)
        tv.text = s
    }

    private fun bindLibrary() {
        biosToggle.isChecked = prefs.getBoolean(KEY_BIOS_ENABLED, false)
        biosToggle.setOnCheckedChangeListener { _, checked ->
            prefs.edit().putBoolean(KEY_BIOS_ENABLED, checked).apply()
            refreshBiosStatus()
        }
        soundToggle.isChecked = prefs.getBoolean(KEY_SOUND, true)
        vibrationToggle.isChecked = prefs.getBoolean(KEY_VIBRATION, true)
        soundToggle.setOnCheckedChangeListener { _, checked ->
            prefs.edit().putBoolean(KEY_SOUND, checked).apply()
            engine.muted = !checked
            muteButton.text = if (checked) "Sound: on" else "Sound: off"
        }
        vibrationToggle.setOnCheckedChangeListener { _, checked ->
            prefs.edit().putBoolean(KEY_VIBRATION, checked).apply()
        }
        findViewById<Button>(R.id.openRomButton).setOnClickListener {
            val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = "*/*"
                putExtra(Intent.EXTRA_MIME_TYPES, arrayOf("application/octet-stream", "application/x-gba-rom"))
            }
            romPicker.launch(intent)
        }
        findViewById<Button>(R.id.setBiosButton).setOnClickListener {
            val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = "*/*"
            }
            biosPicker.launch(intent)
        }
    }

    /** Copy the bundled emibios asset to files/bios/ on first run and
     *  register it, so BIOS boot is one toggle away. Never overrides a
     *  user-picked BIOS. Does NOT enable BIOS by default: the BIOS-less
     *  boot uses native SWI services and is measurably faster. */
    private fun ensureBundledBios() {
        val existing = prefs.getString(KEY_BIOS_PATH, null)
        if (existing != null && File(existing).exists()) return
        val dest = File(File(filesDir, "bios").apply { mkdirs() }, "gba_bios.bin")
        if (!dest.exists()) {
            runCatching {
                assets.open("gba_bios.bin").use { input ->
                    dest.outputStream().use { input.copyTo(it) }
                }
            }.onFailure {
                android.util.Log.w("MainActivity", "bundled BIOS copy failed", it)
                return
            }
        }
        if (prefs.getString(KEY_BIOS_PATH, null) == null) {
            prefs.edit().putString(KEY_BIOS_PATH, dest.absolutePath).apply()
        }
    }

    private fun refreshBiosStatus() {
        val path = prefs.getString(KEY_BIOS_PATH, null)
        val enabled = prefs.getBoolean(KEY_BIOS_ENABLED, false)
        biosStatus.text = when {
            enabled && path != null && File(path).exists() -> "BIOS: enabled (${File(path).name})"
            path != null && File(path).exists() -> "BIOS: available (${File(path).name}) - BIOS-less boot (faster)"
            else -> "BIOS: not set (BIOS-less boot)"
        }
    }

    private fun refreshGameList() {
        gameList.removeAllViews()
        val files = (romsDir.listFiles { f -> f.isFile && f.name.lowercase().endsWith(".gba") }
            ?: emptyArray())
            .sortedByDescending { it.lastModified() }
        if (files.isEmpty()) {
            gameList.addView(TextView(this).apply {
                text = "No games yet.\nTap \"Open ROM\" and pick a .gba file."
                setTextColor(0xFF9AA7B8.toInt())
                setPadding(8, 16, 8, 16)
            })
            return
        }
        for (file in files) {
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                setPadding(12, 14, 12, 14)
                background = GradientDrawable().apply {
                    setColor(0xFF151C26.toInt())
                    cornerRadius = 12f
                    setStroke(1, 0xFF26303F.toInt())
                }
                layoutParams = LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                ).apply { setMargins(0, 0, 0, 10) }
            }
            row.addView(TextView(this).apply {
                text = file.name.removeSuffix(".gba").removeSuffix(".GBA")
                setTextColor(Color.WHITE)
                textSize = 17f
                setTypeface(Typeface.DEFAULT_BOLD)
            })
            row.addView(TextView(this).apply {
                text = "%.1f MB".format(file.length() / 1_048_576.0)
                setTextColor(0xFF9AA7B8.toInt())
                textSize = 13f
            })
            row.setOnClickListener { startGame(file.absolutePath) }
            row.setOnLongClickListener {
                file.delete()
                refreshGameList()
                Toast.makeText(this, "Deleted ${file.name}", Toast.LENGTH_SHORT).show()
                true
            }
            gameList.addView(row)
        }
    }

    // -------------------------------------------------------------- game

    private fun bindGameControls() {
        val dpad = findViewById<DPadView>(R.id.dpad)
        dpad.bind(input)
        fun bindButton(id: Int, mask: Int, label: String, shape: TouchButton.Shape) {
            val btn = findViewById<TouchButton>(id)
            btn.bind(mask, input, label, shape)
            btn.onPress = { vibrate() }
        }
        bindButton(R.id.buttonA, Keys.A, "A", TouchButton.Shape.CIRCLE)
        bindButton(R.id.buttonB, Keys.B, "B", TouchButton.Shape.CIRCLE)
        bindButton(R.id.buttonStart, Keys.START, "START", TouchButton.Shape.PILL)
        bindButton(R.id.buttonSelect, Keys.SELECT, "SELECT", TouchButton.Shape.PILL)
        bindButton(R.id.buttonL, Keys.L, "L", TouchButton.Shape.PILL)
        bindButton(R.id.buttonR, Keys.R, "R", TouchButton.Shape.PILL)
    }

    private fun bindTopBar() {
        findViewById<Button>(R.id.pauseButton).setOnClickListener { pauseGame() }
        findViewById<Button>(R.id.quickSaveButton).setOnClickListener {
            toastIf(engine.saveState(filesDir, SLOT_QUICK), "State saved", "Save failed")
        }
        findViewById<Button>(R.id.quickLoadButton).setOnClickListener {
            toastIf(engine.loadState(filesDir, SLOT_QUICK), "State loaded", "No quick state / load failed")
        }
        findViewById<Button>(R.id.resetButton).setOnClickListener { resetGame() }
        findViewById<Button>(R.id.menuButton).setOnClickListener { quitToLibrary() }
        speedButton.setOnClickListener {
            engine.speed = if (engine.speed < 1.5f) 2f else 1f
            speedButton.text = "${engine.speed.toInt()}x"
        }
        muteButton.setOnClickListener {
            engine.muted = !engine.muted
            prefs.edit().putBoolean(KEY_SOUND, !engine.muted).apply()
            soundToggle.isChecked = !engine.muted
            muteButton.text = if (engine.muted) "Sound: off" else "Sound: on"
        }
    }

    private fun bindPauseOverlay() {
        findViewById<Button>(R.id.resumeButton).setOnClickListener { resumeGame() }
        findViewById<Button>(R.id.pauseResetButton).setOnClickListener {
            hidePauseOverlay()
            resetGame()
        }
        findViewById<Button>(R.id.quitButton).setOnClickListener { quitToLibrary() }
        for (slot in 1..3) {
            findViewById<Button>(resources.getIdentifier("saveSlot$slot", "id", packageName))
                .setOnClickListener {
                    toastIf(engine.saveState(filesDir, slot), "Slot $slot saved", "Save failed")
                }
            findViewById<Button>(resources.getIdentifier("loadSlot$slot", "id", packageName))
                .setOnClickListener {
                    toastIf(engine.loadState(filesDir, slot), "Slot $slot loaded", "Load failed")
                }
        }
    }

    private fun startGame(romPath: String) {
        val bios = if (prefs.getBoolean(KEY_BIOS_ENABLED, false)) {
            prefs.getString(KEY_BIOS_PATH, null)?.takeIf { File(it).exists() }
        } else null
        if (!engine.start(romPath, bios)) {
            Toast.makeText(this, "Could not load ROM", Toast.LENGTH_LONG).show()
            return
        }
        engine.muted = !prefs.getBoolean(KEY_SOUND, true)
        muteButton.text = if (engine.muted) "Sound: off" else "Sound: on"
        recordRecent(romPath)
        inGame = true
        libraryScreen.visibility = View.GONE
        gameScreen.visibility = View.VISIBLE
        pauseOverlay.visibility = View.GONE
        enterImmersive()
    }

    private fun pauseGame() {
        if (!inGame) return
        engine.pause()
        pauseOverlay.visibility = View.VISIBLE
    }

    private fun resumeGame() {
        hidePauseOverlay()
        engine.resume()
    }

    private fun hidePauseOverlay() {
        pauseOverlay.visibility = View.GONE
    }

    private fun resetGame() {
        if (engine.reset()) {
            Toast.makeText(this, "Game reset", Toast.LENGTH_SHORT).show()
        } else {
            Toast.makeText(this, "Reset failed", Toast.LENGTH_SHORT).show()
        }
    }

    private fun quitToLibrary() {
        engine.release()
        input.clearAll()
        screenView.clear()
        inGame = false
        wasPausedBySystem = false
        pauseOverlay.visibility = View.GONE
        gameScreen.visibility = View.GONE
        libraryScreen.visibility = View.VISIBLE
        exitImmersive()
        refreshGameList()
    }

    private fun showLibrary() {
        inGame = false
        gameScreen.visibility = View.GONE
        libraryScreen.visibility = View.VISIBLE
        exitImmersive()
    }

    private fun toastIf(ok: Boolean, okMsg: String, failMsg: String) {
        Toast.makeText(this, if (ok) okMsg else failMsg, Toast.LENGTH_SHORT).show()
    }

    private fun recordRecent(path: String) {
        val list = prefs.getString(KEY_RECENTS, "").orEmpty()
            .split("\n").filter { it.isNotEmpty() && it != path }.toMutableList()
        list.add(0, path)
        prefs.edit().putString(KEY_RECENTS, list.take(20).joinToString("\n")).apply()
    }

    private fun vibrate() {
        if (!prefs.getBoolean(KEY_VIBRATION, true)) return
        val vibrator = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            getSystemService(VibratorManager::class.java)?.defaultVibrator
        } else {
            @Suppress("DEPRECATION")
            getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
        }
        vibrator?.let {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                it.vibrate(VibrationEffect.createOneShot(12, VibrationEffect.DEFAULT_AMPLITUDE))
            } else {
                @Suppress("DEPRECATION")
                it.vibrate(12)
            }
        }
    }

    private fun enterImmersive() {
        window.insetsController?.apply {
            hide(android.view.WindowInsets.Type.systemBars())
            systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
    }

    private fun exitImmersive() {
        window.insetsController?.show(android.view.WindowInsets.Type.systemBars())
    }

    // ---------------------------------------------------- hardware input

    override fun onKeyDown(keyCode: Int, event: KeyEvent?): Boolean {
        if (!inGame) return super.onKeyDown(keyCode, event)
        when (keyCode) {
            KeyEvent.KEYCODE_MENU -> {
                if (engine.paused) resumeGame() else pauseGame()
                return true
            }
            KeyEvent.KEYCODE_BACK -> {
                if (pauseOverlay.visibility == View.VISIBLE) resumeGame() else pauseGame()
                return true
            }
            KeyEvent.KEYCODE_DPAD_UP -> input.set(Keys.UP, true)
            KeyEvent.KEYCODE_DPAD_DOWN -> input.set(Keys.DOWN, true)
            KeyEvent.KEYCODE_DPAD_LEFT -> input.set(Keys.LEFT, true)
            KeyEvent.KEYCODE_DPAD_RIGHT -> input.set(Keys.RIGHT, true)
            KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER -> input.set(Keys.START, true)
            KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_Z -> input.set(Keys.A, true)
            KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_X -> input.set(Keys.B, true)
            KeyEvent.KEYCODE_BUTTON_X -> input.set(Keys.A, true)
            KeyEvent.KEYCODE_BUTTON_Y -> input.set(Keys.B, true)
            KeyEvent.KEYCODE_BUTTON_1 -> input.set(Keys.L, true)
            KeyEvent.KEYCODE_BUTTON_2 -> input.set(Keys.R, true)
            KeyEvent.KEYCODE_BUTTON_START -> input.set(Keys.START, true)
            KeyEvent.KEYCODE_BUTTON_SELECT -> input.set(Keys.SELECT, true)
            KeyEvent.KEYCODE_SPACE -> input.set(Keys.START, true)
            KeyEvent.KEYCODE_SHIFT_RIGHT -> input.set(Keys.SELECT, true)
            else -> return super.onKeyDown(keyCode, event)
        }
        return true
    }

    override fun onKeyUp(keyCode: Int, event: KeyEvent?): Boolean {
        if (!inGame) return super.onKeyUp(keyCode, event)
        when (keyCode) {
            KeyEvent.KEYCODE_DPAD_UP -> input.set(Keys.UP, false)
            KeyEvent.KEYCODE_DPAD_DOWN -> input.set(Keys.DOWN, false)
            KeyEvent.KEYCODE_DPAD_LEFT -> input.set(Keys.LEFT, false)
            KeyEvent.KEYCODE_DPAD_RIGHT -> input.set(Keys.RIGHT, false)
            KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER -> input.set(Keys.START, false)
            KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_Z, KeyEvent.KEYCODE_BUTTON_X -> input.set(Keys.A, false)
            KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_X, KeyEvent.KEYCODE_BUTTON_Y -> input.set(Keys.B, false)
            KeyEvent.KEYCODE_BUTTON_1 -> input.set(Keys.L, false)
            KeyEvent.KEYCODE_BUTTON_2 -> input.set(Keys.R, false)
            KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_SPACE -> input.set(Keys.START, false)
            KeyEvent.KEYCODE_BUTTON_SELECT, KeyEvent.KEYCODE_SHIFT_RIGHT -> input.set(Keys.SELECT, false)
            else -> return super.onKeyUp(keyCode, event)
        }
        return true
    }

    // ------------------------------------------------------------- utils

    /** Copy a SAF content URI into a file in [dir]; returns the file or null. */
    private fun copyUriToFile(uri: android.net.Uri, dir: File, fallbackExt: String): File? {
        return try {
            val name = queryDisplayName(uri) ?: "imported$fallbackExt"
            val safe = name.replace(Regex("[^A-Za-z0-9._-]"), "_")
            val dest = File(dir, safe)
            contentResolver.openInputStream(uri)?.use { input ->
                FileOutputStream(dest).use { out -> input.copyTo(out) }
            } ?: return null
            dest
        } catch (e: Exception) {
            Toast.makeText(this, "Import failed: ${e.message}", Toast.LENGTH_LONG).show()
            null
        }
    }

    private fun queryDisplayName(uri: android.net.Uri): String? {
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) {
                return cursor.getString(cursor.getColumnIndexOrThrow(OpenableColumns.DISPLAY_NAME))
            }
        }
        return null
    }

    companion object {
        private const val PREFS = "compuai-gba"
        private const val KEY_BIOS_PATH = "bios_path"
    private const val KEY_BIOS_ENABLED = "bios_enabled"
        private const val KEY_SOUND = "sound"
        private const val KEY_VIBRATION = "vibration"
        private const val KEY_RECENTS = "recents"
        private const val SLOT_QUICK = 0
    }
}
