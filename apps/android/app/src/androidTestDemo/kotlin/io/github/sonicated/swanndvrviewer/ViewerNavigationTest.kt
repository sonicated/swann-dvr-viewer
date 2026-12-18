package io.github.sonicated.swanndvrviewer

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class ViewerNavigationTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun compactWindowUsesBottomNavigationAndSwitchesTabs() {
        compose.setContent {
            var selected by remember { mutableStateOf(ViewerTab.Live) }
            MaterialTheme {
                AdaptiveNavigationScaffold(
                    selectedTab = selected,
                    expanded = false,
                    onTabSelected = { selected = it },
                ) {
                    androidx.compose.material3.Text("Current: ${selected.name}")
                }
            }
        }

        compose.onNodeWithTag("viewer-navigation-bar").assertExists()
        compose.onNodeWithTag("viewer-navigation-rail").assertDoesNotExist()
        compose.onNodeWithText("Recordings").performClick()
        compose.onNodeWithText("Current: Recordings").assertExists()
    }

    @Test
    fun expandedWindowUsesNavigationRail() {
        compose.setContent {
            MaterialTheme {
                AdaptiveNavigationScaffold(
                    selectedTab = ViewerTab.Live,
                    expanded = true,
                    onTabSelected = {},
                ) {
                    androidx.compose.material3.Text("Live content")
                }
            }
        }

        compose.onNodeWithTag("viewer-navigation-rail").assertExists()
        compose.onNodeWithTag("viewer-navigation-bar").assertDoesNotExist()
        compose.onNodeWithText("Live content").assertExists()
    }
}
