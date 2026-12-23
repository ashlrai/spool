import unittest

from other import answer


class Other(unittest.TestCase):
    def test_answer(self):
        self.assertEqual(answer(), 2)
