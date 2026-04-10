#! /bin/bash

# Create a virtual environment if it doesn't exist
if [ ! -d ".venv" ]; then
    python3 -m venv .venv
fi

# Activate the virtual environment
source .venv/bin/activate

# Install the dependencies
pip install --upgrade pip
pip install -e .

# Run the application
uvicorn secretary.app:app --host 0.0.0.0 --port 8000 --reload
